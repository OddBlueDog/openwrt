//! The core object's handlers: what they read under `/proc` and `/sys`, the
//! programs they run (`tc`, `ethtool`, the `ports` tool) and the neighbour
//! table (netlink).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::uc;
use milkflint_sys::uci::Uci;
use milkflint_sys::{Clock, Cmd, Root, Runner, netlink};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

use super::model::{self, Irq};

/// The MT7986 frame engine's receive rings' interrupts by GIC number.
pub const RING_GIC: [i64; 4] = [221, 222, 223, 224];
/// Its send side's.
pub const TX_GIC: i64 = 229;
/// The Wi-Fi radios' readings, left by the sensor recorder.
pub const WIFI_TEMPS: &str = "/tmp/milkflint/wifi-temps.json";

/// What the handlers read with.
#[derive(Debug)]
pub struct Sys<R, C> {
    /// Files.
    pub root: Root,
    /// Programs.
    pub runner: R,
    /// Time.
    pub clock: C,
}

impl<R: Runner, C: Clock> Sys<R, C> {
    fn read(&self, path: &str) -> Option<String> {
        self.root.read(path).ok().flatten()
    }

    fn read_or_empty(&self, path: &str) -> String {
        self.read(path).unwrap_or_default()
    }

    /// `/proc`'s numeric entries, in its order.
    fn pids(&self) -> Vec<String> {
        self.root
            .list("/proc")
            .into_iter()
            .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            .collect()
    }

    async fn run(&self, program: &str, args: &[&str]) -> String {
        let cmd = Cmd::new(program)
            .args(args.iter().copied())
            .timeout(Duration::from_secs(10));
        self.runner
            .run(cmd)
            .await
            .map_or_else(|_| String::new(), |o| o.stdout_text())
    }

    /// Thermal zones and hwmon sensors, a radio's from the recorder's file.
    pub fn temperatures(&self) -> Vec<Value> {
        let wifi: Option<Value> = self
            .read(WIFI_TEMPS)
            .and_then(|t| serde_json::from_str(&t).ok());
        let now = i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX);
        let taken = wifi
            .as_ref()
            .and_then(|w| w.get("t"))
            .map_or(0.0, |t| uc::plus(Some(t)).as_f64());
        #[allow(clippy::cast_precision_loss, reason = "epoch seconds fit a double")]
        // ucode's `time() - t > 180`: false for NaN, so a bad `t` keeps the file
        let wifi = wifi.filter(|_| {
            ((now as f64) - taken).partial_cmp(&180.0) != Some(std::cmp::Ordering::Greater)
        });
        let mut out = Vec::new();
        for tz in self.root.list("/sys/class/thermal") {
            let zone = tz
                .strip_prefix("thermal_zone")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            if !zone {
                continue;
            }
            let Some(t) = uc::num(
                self.read(&format!("/sys/class/thermal/{tz}/temp"))
                    .as_deref(),
            ) else {
                continue;
            };
            let name = self
                .read(&format!("/sys/class/thermal/{tz}/type"))
                .map_or_else(|| tz.clone(), |s| s.trim().to_owned());
            out.push(json!({ "name": name, "celsius": milli(&t) }));
        }
        for hw in self.root.list("/sys/class/hwmon") {
            let base = format!("/sys/class/hwmon/{hw}");
            let name = self
                .read(&format!("{base}/name"))
                .map_or_else(|| hw.clone(), |s| s.trim().to_owned());
            let dev = self
                .root
                .real_path(format!("{base}/device"))
                .unwrap_or_default();
            // a thermal zone's own hwmon (cpu_thermal): the same sensor, listed above
            if dev.contains("/virtual/thermal/") {
                continue;
            }
            let wiphy = dev.rsplit_once("/ieee80211/").and_then(|(_, phy)| {
                phy.strip_prefix("phy")
                    .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    .map(|_| phy.to_owned())
            });
            let port = if dev.contains("/mdio_bus/") {
                self.phy_port(&dev)
            } else {
                None
            };
            for f in self.root.list(&base) {
                let Some(n) = f
                    .strip_prefix("temp")
                    .and_then(|r| r.strip_suffix("_input"))
                else {
                    continue;
                };
                if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                let t = if wiphy.is_some() {
                    wifi.as_ref()
                        .and_then(|w| w.get("temps"))
                        .and_then(|t| t.get(format!("{hw}/{f}")))
                        .filter(|v| !v.is_null())
                        .cloned()
                } else {
                    uc::num(self.read(&format!("{base}/{f}")).as_deref())
                };
                let Some(t) = t else { continue };
                let label = self
                    .read(&format!("{base}/temp{n}_label"))
                    .map_or_else(String::new, |s| s.trim().to_owned());
                let shown = if label.is_empty() {
                    name.clone()
                } else {
                    format!("{name} {label}")
                };
                out.push(
                    json!({ "name": shown, "celsius": milli(&t), "wiphy": wiphy, "port": port }),
                );
            }
        }
        out
    }

    /// The network port whose device-tree node points at an Ethernet PHY's.
    fn phy_port(&self, dev: &str) -> Option<String> {
        let rel = dev
            .strip_prefix(&self.root.path("/").to_string_lossy().into_owned())
            .map_or_else(
                || dev.to_owned(),
                |r| format!("/{}", r.trim_start_matches('/')),
            );
        let phandle = self
            .root
            .read_bytes(format!("{rel}/of_node/phandle"))
            .ok()
            .flatten()?;
        self.root.list("/sys/class/net").into_iter().find(|n| {
            self.root
                .read_bytes(format!("/sys/class/net/{n}/of_node/phy-handle"))
                .ok()
                .flatten()
                .as_ref()
                == Some(&phandle)
        })
    }

    /// The port a PPPoE session runs over (where its packets arrive), any
    /// other device as it is.
    pub fn session_port(&self, dev: Option<&str>) -> Option<String> {
        let dev = dev?;
        let ppp = self
            .read(&format!("/sys/class/net/{dev}/type"))
            .is_some_and(|t| t.trim() == "512");
        let pppoe = dev.strip_prefix("pppoe-").is_some_and(|n| {
            !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
        if !ppp || !pppoe {
            return Some(dev.to_owned());
        }
        let network = Uci::new(self.root.clone()).load("network").ok().flatten();
        let device = network
            .as_ref()
            .and_then(|p| p.get(dev.get(6..).unwrap_or_default(), "device"))
            .map(|v| match v {
                milkflint_sys::uci::UciValue::Single(s) => s.clone(),
                milkflint_sys::uci::UciValue::List(l) => l.join(" "),
            });
        let mut port = device.unwrap_or_default();
        if port.is_empty()
            || !port
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Some(dev.to_owned());
        }
        for _ in 0..4 {
            let lower: Vec<String> = self
                .root
                .list(format!("/sys/class/net/{port}"))
                .into_iter()
                .filter(|f| f.starts_with("lower_"))
                .collect();
            let [only] = lower.as_slice() else { break };
            only.get(6..).unwrap_or_default().clone_into(&mut port);
        }
        // a VLAN netifd hasn't made yet: its name's part before the ".N"
        if self.root.exists(format!("/sys/class/net/{port}")) {
            Some(port)
        } else {
            Some(port.split('.').next().unwrap_or_default().to_owned())
        }
    }

    /// Which CPUs do the network work: the frame engine's NAPI threads' and
    /// RPS on the WAN port.
    pub fn steering(&self, dev: Option<&str>) -> Value {
        let mut napi: Vec<u32> = Vec::new();
        for pid in self.pids() {
            if !self
                .read_or_empty(&format!("/proc/{pid}/comm"))
                .starts_with("napi/mtk_eth-")
            {
                continue;
            }
            for c in model::cpus_allowed(&self.read_or_empty(&format!("/proc/{pid}/status"))) {
                if !napi.contains(&c) {
                    napi.push(c);
                }
            }
        }
        let mut rps: Vec<u32> = Vec::new();
        if let Some(dev) = dev {
            for q in self.root.list(format!("/sys/class/net/{dev}/queues")) {
                if q.starts_with("rx-") {
                    for c in model::cpu_mask(
                        &self.read_or_empty(&format!("/sys/class/net/{dev}/queues/{q}/rps_cpus")),
                    ) {
                        if !rps.contains(&c) {
                            rps.push(c);
                        }
                    }
                }
            }
        }
        napi.sort_unstable();
        rps.sort_unstable();
        json!({ "cpus": model::cpu_count(&self.read_or_empty("/proc/stat")), "napi": napi, "rps": rps })
    }

    fn interrupts(&self) -> Vec<Irq> {
        model::interrupts(&self.read_or_empty("/proc/interrupts"))
    }

    fn irq_value(&self, i: Option<&Irq>) -> Value {
        i.map_or(Value::Null, |i| {
            let list = self
                .read(&format!("/proc/irq/{}/effective_affinity_list", i.irq))
                .or_else(|| self.read(&format!("/proc/irq/{}/smp_affinity_list", i.irq)))
                .unwrap_or_default();
            json!({ "irq": i.irq, "cpus": model::cpu_list(&list), "count": i.count })
        })
    }

    fn net_threads(&self) -> Vec<Value> {
        self.pids()
            .into_iter()
            .filter_map(|pid| {
                let comm = self
                    .read_or_empty(&format!("/proc/{pid}/comm"))
                    .trim()
                    .to_owned();
                if !model::is_net_thread(&comm) {
                    return None;
                }
                Some(model::net_thread(
                    pid.parse().unwrap_or(0),
                    &comm,
                    &self.read_or_empty(&format!("/proc/{pid}/stat")),
                    &self.read_or_empty(&format!("/proc/{pid}/status")),
                    &self.read_or_empty(&format!("/proc/{pid}/schedstat")),
                ))
            })
            .collect()
    }

    async fn rss_table(&self) -> Value {
        let out = self.run("/usr/libexec/milkflint/ports", &["rss"]).await;
        let dev = out.trim();
        let dev = if !dev.is_empty()
            && dev
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            dev
        } else {
            "eth1"
        };
        let text = self.run("/usr/sbin/ethtool", &["-x", dev]).await;
        model::rss_table(dev, &text).unwrap_or(Value::Null)
    }

    /// Where the network work runs: rings, threads, RPS, XPS, the RSS table.
    pub async fn pipeline(&self) -> Value {
        let irqs = self.interrupts();
        let threads = self.net_threads();
        let name_of = |t: &Value| {
            t.get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let mut eth: Vec<&Value> = threads
            .iter()
            .filter(|t| name_of(t).starts_with("napi/mtk_eth-"))
            .collect();
        eth.sort_by_key(|t| {
            uc::to_number(name_of(t).get(13..).unwrap_or_default())
                .as_i64()
                .unwrap_or(0)
        });
        let rings_napi = eth.len() == RING_GIC.len().saturating_add(1);
        let thread = |t: Option<&&Value>| {
            t.map_or(Value::Null, |t| {
                json!({ "name": t["name"], "cpus": t["cpus"], "time": t["time"], "wait": t["wait"], "runs": t["runs"] })
            })
        };
        let ethernet = |gic: i64| {
            irqs.iter()
                .find(|x| x.gic == Some(gic) && x.name.contains("ethernet"))
        };
        let mut rings = Vec::new();
        for (n, gic) in RING_GIC.iter().enumerate() {
            if let Some(i) = ethernet(*gic) {
                let t = if rings_napi {
                    thread(eth.get(n.saturating_add(1)))
                } else {
                    Value::Null
                };
                rings.push(json!({ "ring": n, "irq": self.irq_value(Some(i)), "thread": t }));
            }
        }
        let rss = if rings.len() == RING_GIC.len() {
            self.rss_table().await
        } else {
            Value::Null
        };
        json!({
            "cpu": model::cpu_times(&self.read_or_empty("/proc/stat")),
            "rss": rss,
            "rings": rings,
            "tx": {
                "irq": self.irq_value(ethernet(TX_GIC)),
                "thread": if rings_napi { thread(eth.first()) } else { Value::Null },
            },
            // without the rings (an older image), the frame engine's threads unsorted
            "eth_threads": if rings_napi { Vec::new() } else { eth.iter().map(|t| thread(Some(t))).collect() },
            "wifi": {
                "irqs": irqs.iter().filter(|x| x.name.starts_with("mt79") || x.name.starts_with("mt76")).map(|i| {
                    let mut v = json!({ "name": i.name });
                    if let (Some(o), Value::Object(rest)) = (v.as_object_mut(), self.irq_value(Some(i))) {
                        o.extend(rest);
                    }
                    v
                }).collect::<Vec<_>>(),
                "threads": threads.iter().filter(|t| !name_of(t).starts_with("napi/mtk_eth-")).map(|t| thread(Some(&t))).collect::<Vec<_>>(),
            },
            "rps": self.rps(),
            "xps": self.xps(),
        })
    }

    fn rps(&self) -> Vec<Value> {
        let mut out = Vec::new();
        for dev in self.root.list("/sys/class/net") {
            if !self
                .root
                .real_path(format!("/sys/class/net/{dev}/device/driver"))
                .is_some_and(|p| p.ends_with("mtk_soc_eth"))
            {
                continue;
            }
            let mut qs: Vec<String> = self
                .root
                .list(format!("/sys/class/net/{dev}/queues"))
                .into_iter()
                .filter(|q| q.starts_with("rx-"))
                .collect();
            qs.sort_by_key(|q| q.get(3..).and_then(|n| n.parse::<u64>().ok()).unwrap_or(0));
            let mut queues: Vec<Vec<u32>> = qs
                .iter()
                .map(|q| {
                    model::cpu_mask(
                        &self.read_or_empty(&format!("/sys/class/net/{dev}/queues/{q}/rps_cpus")),
                    )
                })
                .collect();
            // with mtk_eth's dsa_gro, the switch's ports hand on at their own first queues
            let dsa_gro = self
                .read("/sys/module/mtk_eth/parameters/dsa_gro")
                .is_some_and(|s| s.trim() == "Y");
            if dsa_gro && let Some(first) = queues.first_mut() {
                for port in self.root.list("/sys/class/net") {
                    if self
                        .root
                        .real_path(format!("/sys/class/net/{port}/lower_{dev}"))
                        .is_some()
                    {
                        for c in
                            model::cpu_mask(&self.read_or_empty(&format!(
                                "/sys/class/net/{port}/queues/rx-0/rps_cpus"
                            )))
                        {
                            if !first.contains(&c) {
                                first.push(c);
                            }
                        }
                    }
                }
            }
            if let Some(first) = queues.first_mut() {
                first.sort_unstable();
            }
            out.push(json!({ "dev": dev, "queues": queues }));
        }
        out
    }

    fn xps(&self) -> Vec<Value> {
        let mut out = Vec::new();
        for dev in self.root.list("/sys/class/net") {
            if !dev.starts_with("ifb") {
                continue;
            }
            let mut tx: Vec<String> = self
                .root
                .list(format!("/sys/class/net/{dev}/queues"))
                .into_iter()
                .filter(|q| {
                    q.strip_prefix("tx-")
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                })
                .collect();
            tx.sort_by_key(|q| q.get(3..).and_then(|n| n.parse::<u64>().ok()).unwrap_or(0));
            if tx.len() > 1 {
                let queues: Vec<Vec<u32>> =
                    tx.iter()
                        .map(|q| {
                            model::cpu_mask(&self.read_or_empty(&format!(
                                "/sys/class/net/{dev}/queues/{q}/xps_cpus"
                            )))
                        })
                        .collect();
                out.push(json!({ "dev": dev, "queues": queues }));
            }
        }
        out
    }

    /// Every process, as top lists them.
    pub fn processes(&self) -> Value {
        let names = model::user_names(&self.read_or_empty("/etc/passwd"));
        let user_of = |uid: &str| names.get(uid).cloned().unwrap_or_else(|| uid.to_owned());
        let list: Vec<Value> = self
            .pids()
            .into_iter()
            .filter_map(|pid| {
                let stat = self.read_or_empty(&format!("/proc/{pid}/stat"));
                let status = self.read(&format!("/proc/{pid}/status"));
                let cmdline = self
                    .root
                    .read_bytes(format!("/proc/{pid}/cmdline"))
                    .ok()
                    .flatten()
                    .map(|b| String::from_utf8_lossy(&b).into_owned());
                model::process(
                    pid.parse().unwrap_or(0),
                    &stat,
                    status.as_deref(),
                    cmdline.as_deref(),
                    &user_of,
                )
            })
            .collect();
        let meminfo = self.read_or_empty("/proc/meminfo");
        let cpus = model::cpu_times(&self.read_or_empty("/proc/stat"));
        let all = cpus
            .iter()
            .find(|c| c.get("name").and_then(Value::as_str) == Some("cpu"));
        let uptime = self.read("/proc/uptime").unwrap_or_else(|| "0".to_owned());
        let uptime = uc::to_number(uptime.split(' ').next().unwrap_or_default())
            .to_json()
            .unwrap_or(Value::Null);
        json!({
            "uptime": uptime,
            "cpu": { "total": all.map_or_else(|| json!(0), |a| a["total"].clone()), "idle": all.map_or_else(|| json!(0), |a| a["idle"].clone()) },
            "cores": cpus.len().saturating_sub(1),
            "memory": { "total": model::meminfo_bytes(&meminfo, "MemTotal"), "available": model::meminfo_bytes(&meminfo, "MemAvailable") },
            "processes": list,
        })
    }

    /// IPv4 neighbours with the kernel's reachability state.
    pub fn neighbors(&self) -> Value {
        let names: HashMap<i32, String> = self
            .root
            .list("/sys/class/net")
            .into_iter()
            .filter_map(|n| {
                let idx = self
                    .read(&format!("/sys/class/net/{n}/ifindex"))?
                    .trim()
                    .parse()
                    .ok()?;
                Some((idx, n))
            })
            .collect();
        let list: Vec<Value> = netlink::neighbors(netlink::AF_INET)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|n| {
                let dev = names.get(&n.ifindex).cloned();
                let mac = n.lladdr_text()?;
                if dev.as_deref() == Some("lo") || mac == "00:00:00:00:00:00" || mac.is_empty() {
                    return None;
                }
                Some(json!({ "ip": n.dst.map(|ip| ip.to_string()), "mac": mac, "dev": dev, "state": n.state }))
            })
            .collect();
        json!({ "neighbors": list })
    }

    /// CPU times, temperatures, connection tracking.
    pub fn stats(&self) -> Value {
        json!({
            "cpu": model::cpu_times(&self.read_or_empty("/proc/stat")),
            "temperatures": self.temperatures(),
            "conntrack": {
                "count": uc::num(self.read("/proc/sys/net/netfilter/nf_conntrack_count").as_deref()),
                "max": uc::num(self.read("/proc/sys/net/netfilter/nf_conntrack_max").as_deref()),
            },
        })
    }

    // A command can fail after printing valid-looking output.
    async fn checked(&self, program: &str, args: &[&str]) -> Option<String> {
        let cmd = Cmd::new(program)
            .args(args.iter().copied())
            .timeout(Duration::from_secs(10));
        let out = self.runner.run(cmd).await.ok()?;
        if !out.success() || out.truncated {
            return None;
        }
        String::from_utf8(out.stdout).ok()
    }

    fn kernel_flag(&self, module: &str, name: &str) -> Option<bool> {
        match self
            .read(&format!("/sys/module/{module}/parameters/{name}"))?
            .trim()
        {
            "1" | "Y" | "y" => Some(true),
            "0" | "N" | "n" => Some(false),
            _ => None,
        }
    }

    async fn priority_status(&self) -> Value {
        use crate::priorities::{NFT, STATUS, counters};
        let read = || {
            self.root
                .read_json(STATUS)
                .filter(Value::is_object)
                .unwrap_or_else(|| {
                    json!({
                        "message": "Waiting for traffic priorities.",
                        "classifier_state": "uncertain"
                    })
                })
        };
        let state = read();
        let text = self
            .checked(NFT, &["list", "counters", "table", "inet", "mf_priorities"])
            .await;
        // The table can be replaced during the nft read. Ignore unrelated
        // detector updates, which never change its generation.
        let after = read();
        let same = same_installation(&state, &after);
        let sample = text.as_deref().and_then(counters).filter(|_| same);
        let mut out = if same { state } else { after };
        if let Some(obj) = out.as_object_mut() {
            let ok = sample.is_some();
            let (hits, bytes) = sample.unwrap_or_default();
            obj.extend([
                ("counters_ok".to_owned(), json!(ok)),
                ("hits".to_owned(), json!(hits)),
                ("bytes".to_owned(), json!(bytes)),
                (
                    "dscp_learn".to_owned(),
                    json!(self.kernel_flag("nf_conntrack", "dscp_learn")),
                ),
                (
                    "dscp_restore".to_owned(),
                    json!(self.kernel_flag("sch_cake", "dscp_restore")),
                ),
            ]);
        }
        out
    }

    /// The CAKE queues installed, with tc's statistics, and the WAN port's
    /// steering.
    pub async fn sqm_status(&self) -> Value {
        let parsed = self
            .checked("/sbin/tc", &["-s", "-j", "qdisc", "show"])
            .await
            .and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok())
            .filter(|rows| {
                rows.iter().all(|q| {
                    q.get("kind").is_some_and(Value::is_string)
                        && q.get("dev").is_some_and(Value::is_string)
                })
            });
        let ok = parsed.is_some();
        let qdiscs: Vec<Value> = parsed
            .unwrap_or_default()
            .into_iter()
            .filter(|q| {
                matches!(
                    q.get("kind").and_then(Value::as_str),
                    Some("cake" | "cake_mq")
                )
            })
            .collect();
        let wan = qdiscs
            .iter()
            .find(|q| {
                !q.get("dev")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .starts_with("ifb")
            })
            .and_then(|q| q.get("dev").and_then(Value::as_str))
            .map(str::to_owned);
        let port = self.session_port(wan.as_deref());
        json!({ "qdiscs_ok": ok, "qdiscs": qdiscs, "steering": self.steering(port.as_deref()) })
    }

    /// What `sch_cake`'s round-trip measurement and the settings that use it
    /// are doing now (`model::cake_rtt`): the Smart Queue page's live lines.
    pub fn cake_rtt(&self) -> Value {
        model::cake_rtt(|p| self.read(&format!("/sys/module/sch_cake/parameters/{p}")))
    }
}

fn same_installation(before: &Value, after: &Value) -> bool {
    ["generation", "classifier_state"]
        .iter()
        .all(|k| before.get(*k) == after.get(*k))
}

/// m°C as °C (a double, as ucode's `t / 1000.0`).
fn milli(t: &Value) -> Value {
    let n = uc::plus(Some(t)).as_f64();
    serde_json::Number::from_f64(n / 1000.0).map_or(Value::Null, Value::Number)
}

/// The `milkflint` object.
pub fn objects<R: Runner + 'static, C: Clock + 'static>(sys: Sys<R, C>) -> Vec<Object> {
    let sys = Arc::new(sys);
    let for_neighbors = Arc::clone(&sys);
    let for_stats = Arc::clone(&sys);
    let for_sqm = Arc::clone(&sys);
    let for_priorities = Arc::clone(&sys);
    let for_rtt = Arc::clone(&sys);
    let for_pipeline = Arc::clone(&sys);
    let for_processes = sys;
    vec![
        Object::new("milkflint")
            .method("neighbors", NO_ARGS, move |_: Call, (): ()| {
                let s = Arc::clone(&for_neighbors);
                async move { Ok::<_, HandlerError>(s.neighbors()) }
            })
            .method("stats", NO_ARGS, move |_: Call, (): ()| {
                let s = Arc::clone(&for_stats);
                async move { Ok::<_, HandlerError>(s.stats()) }
            })
            .method("sqm_status", NO_ARGS, move |_: Call, (): ()| {
                let s = Arc::clone(&for_sqm);
                async move { Ok::<_, HandlerError>(s.sqm_status().await) }
            })
            .method("priorities", NO_ARGS, move |_: Call, (): ()| {
                let s = Arc::clone(&for_priorities);
                async move { Ok::<_, HandlerError>(s.priority_status().await) }
            })
            .method("cake_rtt", NO_ARGS, move |_: Call, (): ()| {
                let s = Arc::clone(&for_rtt);
                async move { Ok::<_, HandlerError>(s.cake_rtt()) }
            })
            .method("pipeline", NO_ARGS, move |_: Call, (): ()| {
                let s = Arc::clone(&for_pipeline);
                async move { Ok::<_, HandlerError>(s.pipeline().await) }
            })
            .method("processes", NO_ARGS, move |_: Call, (): ()| {
                let s = Arc::clone(&for_processes);
                async move { Ok::<_, HandlerError>(s.processes()) }
            }),
    ]
}

#[cfg(test)]
mod status_tests;
