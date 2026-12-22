//! Feature "tuning": `milkflint.tuning`, what the Performance Tuning page's
//! settings are doing right now.
//!
//! Each radio's best-effort AQL limits (mac80211's debugfs), where packet
//! steering put the network work, how the internet port groups what it
//! receives (GRO), the drivers' latency settings (their module parameters),
//! and whether the Wi-Fi driver runs with Wireless Ethernet Dispatch.
//! Read-only: the settings are uci, and `/etc/init.d/milkflint-tuning` (with
//! the shell tools in `features/tuning/bin`) puts them into effect. Replaces
//! `features/tuning/rpcd.uc`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use milkflint_core::{uc, uc_sort};
use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use milkflint_ubus::{HandlerError, NO_ARGS, Object};
use serde_json::{Map, Value, json};

use crate::core_stats::model as core_model;

/// CPU numbers from a kernel list (`1-3,5`).
pub fn cpu_list(s: &str) -> Vec<u32> {
    core_model::cpu_list(s)
}

/// CPU numbers from a hex mask (`e`, or `ff,00000000`).
pub fn cpu_mask(s: &str) -> Vec<u32> {
    core_model::cpu_mask(s)
}

fn add_all(set: &mut Vec<u32>, cpus: Vec<u32>) {
    for c in cpus {
        if !set.contains(&c) {
            set.push(c);
        }
    }
}

/// `/^[0-9]+$/` read as a number; `None` otherwise.
pub fn param_text(v: &str) -> Option<Value> {
    let v = uc::trim(v);
    (!v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .then(|| uc::to_number(v).to_json())
        .flatten()
}

/// `Y`/`1` on, `N`/`0` off, anything else none.
pub fn flag_text(v: &str) -> Option<bool> {
    match uc::trim(v) {
        "Y" | "1" => Some(true),
        "N" | "0" => Some(false),
        _ => None,
    }
}

/// `key=value` words of a line (`/^([a-z]+)=(.*)$/`), the last of a key
/// counting.
fn words_kv(line: &str) -> Map<String, Value> {
    let mut kv = Map::new();
    for w in line.split(' ') {
        if let Some((k, v)) = w.split_once('=')
            && !k.is_empty()
            && k.bytes().all(|b| b.is_ascii_lowercase())
        {
            let _: Option<Value> = kv.insert(k.to_owned(), json!(v));
        }
    }
    kv
}

/// ethtool's `\nNAME: (on|off)`: a feature on, off, or not listed.
pub fn ethtool_feature(features: &str, name: &str) -> Option<bool> {
    let key = format!("{name}: ");
    features.split('\n').skip(1).find_map(|line| {
        let rest = line.strip_prefix(&key)?;
        if rest.starts_with("on") {
            Some(true)
        } else if rest.starts_with("off") {
            Some(false)
        } else {
            None
        }
    })
}

/// `/gro_max_size ([0-9]+)/`.
fn gro_max_size(link: &str) -> Option<Value> {
    link.match_indices("gro_max_size ").find_map(|(at, k)| {
        let rest = link.get(at.saturating_add(k.len())..)?;
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        (n > 0)
            .then(|| uc::to_number(rest.get(..n)?).to_json())
            .flatten()
    })
}

/// `aql_txq_limit`'s best-effort line (`/\nBE[ \t]+([0-9]+)[ \t]+([0-9]+)/`).
pub fn aql_be(text: &str) -> Option<(Value, Value)> {
    text.split('\n').skip(1).find_map(|line| {
        let rest = line.strip_prefix("BE")?;
        let gap = rest
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        let rest = rest.get(gap..).filter(|_| gap > 0)?;
        let low = rest.bytes().take_while(u8::is_ascii_digit).count();
        let after = rest.get(low..)?;
        let gap2 = after
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        let high_text = after.get(gap2..).filter(|_| gap2 > 0)?;
        let high = high_text.bytes().take_while(u8::is_ascii_digit).count();
        if low == 0 || high == 0 {
            return None;
        }
        let num = |d: &str| uc::to_number(d).to_json().unwrap_or(Value::Null);
        Some((num(rest.get(..low)?), num(high_text.get(..high)?)))
    })
}

/// The kernel's tick rate from `/proc/timer_list`: jiffies start at 2^32 −
/// 300 × HZ and count HZ a second, so HZ = (jiffies − 2^32) / (seconds
/// since boot − 300); `None` too close to 300 s to tell.
pub fn tick_rate(timer_list: &str) -> Option<i64> {
    // `\nKEY([0-9]+)SUFFIX`: the number on the first such line
    let after = |key: &str, suffix: &str| {
        timer_list.split('\n').skip(1).find_map(|l| {
            let rest = l.strip_prefix(key)?;
            let n = rest.bytes().take_while(u8::is_ascii_digit).count();
            let digits = rest
                .get(..n)
                .filter(|_| n > 0 && rest.get(n..).is_some_and(|r| r.starts_with(suffix)))?;
            Some(uc::to_number(digits).as_f64())
        })
    };
    let now = after("now at ", " nsecs")?;
    let jiffies = after("jiffies: ", "")?;
    let since = now / 1e9 - 300.0;
    if since > -30.0 && since < 30.0 {
        return None;
    }
    let guess = (jiffies - 4_294_967_296.0) / since;
    [24_i64, 48, 100, 128, 200, 250, 256, 300, 500, 1000, 1024]
        .into_iter()
        .find(|h| {
            #[allow(clippy::cast_precision_loss, reason = "small constants")]
            let h = *h as f64;
            guess > h * 0.97 && guess < h * 1.03
        })
}

#[derive(Debug)]
struct Tuning<R> {
    root: Root,
    runner: R,
    /// The tick rate once known: it doesn't change.
    hz: Mutex<Option<i64>>,
}

impl<R: Runner> Tuning<R> {
    fn read(&self, path: impl AsRef<std::path::Path>) -> Option<String> {
        self.root.read(path).ok().flatten()
    }

    fn param(&self, path: &str) -> Option<Value> {
        param_text(&self.read(path).unwrap_or_default())
    }

    fn flag(&self, path: &str) -> Option<bool> {
        flag_text(&self.read(path).unwrap_or_default())
    }

    /// A program's output, errors left out (`popen(cmd + ' 2>/dev/null')`).
    async fn run(&self, program: &str, args: &[&str]) -> String {
        let cmd = Cmd::new(program)
            .args(args)
            .timeout(Duration::from_secs(15));
        self.runner
            .run(cmd)
            .await
            .map_or_else(|_| String::new(), |o| o.stdout_text())
    }

    /// The internet port's GRO: what the settings resolve to, and what the
    /// port does now.
    async fn gro(&self) -> Vec<Value> {
        let show = self.run("/usr/libexec/milkflint/gro", &["show"]).await;
        let mut out = Vec::new();
        for line in uc::trim(&show).split('\n') {
            let kv = words_kv(line);
            let s = |k: &str| kv.get(k).and_then(Value::as_str);
            let Some(dev) = s("dev").filter(|d| {
                !d.is_empty()
                    && d.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b'-')
                    })
            }) else {
                continue;
            };
            let features = self.run("/usr/sbin/ethtool", &["-k", dev]).await;
            let link = self
                .run("/sbin/ip", &["-d", "link", "show", "dev", dev])
                .await;
            out.push(json!({
                "dev": dev,
                "mode": s("mode"), "auto": s("auto"), "udp": s("udp") == Some("1"),
                "max": uc::to_number(s("max").unwrap_or_default()).to_json(),
                "whole": s("whole") == Some("1"), "offload": s("offload") == Some("1"),
                "now": {
                    "gro": ethtool_feature(&features, "generic-receive-offload"),
                    "list": ethtool_feature(&features, "rx-gro-list"),
                    "udp": ethtool_feature(&features, "rx-udp-gro-forwarding"),
                    "max": gro_max_size(&link),
                },
            }));
        }
        out
    }

    /// Both PHYs on the MT7986 expose the same device-wide allocator.
    /// Read the first valid report even when that PHY has no AQL file.
    fn wifi(&self) -> (Vec<Value>, Option<Value>) {
        let mut phys: Vec<String> = self
            .root
            .list("/sys/kernel/debug/ieee80211")
            .into_iter()
            .filter(|p| {
                p.strip_prefix("phy")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
            .collect();
        let n = |p: &String| {
            uc::to_number(p.get(3..).unwrap_or_default())
                .as_i64()
                .unwrap_or(0)
        };
        uc_sort::sort_by(&mut phys, |a, b| n(a).cmp(&n(b)));
        let tokens = phys.iter().find_map(|phy| {
            let text = self.read(format!("/sys/kernel/debug/ieee80211/{phy}/mt76/tx_tokens"))?;
            let field = |key: &str| {
                text.lines()
                    .find_map(|line| line.strip_prefix(key))
                    .map(str::trim)
            };
            let mode = field("mode ")?;
            if !matches!(mode, "indexed" | "idr") {
                return None;
            }
            let reason = field("reason ").filter(|s| !s.is_empty());
            Some(json!({ "mode": mode, "reason": reason }))
        });
        let radios = phys
            .into_iter()
            .filter_map(|phy| {
                let (low, high) = aql_be(
                    &self
                        .read(format!("/sys/kernel/debug/ieee80211/{phy}/aql_txq_limit"))
                        .unwrap_or_default(),
                )?;
                let threshold =
                    self.param(&format!("/sys/kernel/debug/ieee80211/{phy}/aql_threshold"));
                Some(json!({ "phy": phy, "low": low, "high": high, "threshold": threshold }))
            })
            .collect();
        (radios, tokens)
    }

    fn lowers(&self, dev: &str) -> Vec<String> {
        self.root
            .list(format!("/sys/class/net/{dev}"))
            .into_iter()
            .filter(|f| f.starts_with("lower_"))
            .collect()
    }

    /// A port with hardware under it that isn't Wi-Fi or stacked on another.
    fn wired(&self, dev: &str) -> bool {
        let p = format!("/sys/class/net/{dev}");
        self.root
            .link_target(format!("{p}/device/driver"))
            .is_some()
            && !self.root.exists(format!("{p}/phy80211"))
            && self.lowers(dev).is_empty()
    }

    /// A port of the DSA switch: its one lower device has DSA's attributes.
    fn dsa_port(&self, dev: &str) -> bool {
        let lower = self.lowers(dev);
        lower.len() == 1
            && lower
                .first()
                .and_then(|l| l.get(6..))
                .is_some_and(|l| self.root.exists(format!("/sys/class/net/{l}/dsa")))
    }

    /// A thread's scheduling policy: `/proc/<pid>/stat` field 41.
    fn policy(&self, pid: &str) -> i64 {
        let stat = self.read(format!("/proc/{pid}/stat")).unwrap_or_default();
        core_model::proc_stat_after_comm(&stat)
            .split(' ')
            .nth(38)
            .map_or(0, |f| uc::to_number(f).as_i64().unwrap_or(0))
    }

    /// Where the network work runs.
    fn steering(&self) -> Value {
        let (mut ethernet, mut wifi, mut rps) = (Vec::new(), Vec::new(), Vec::new());
        let mut realtime = false;
        for pid in self
            .root
            .list("/proc")
            .into_iter()
            .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        {
            let comm = self.read(format!("/proc/{pid}/comm")).unwrap_or_default();
            let of_wifi = core_model::is_wifi_thread(&comm);
            if !of_wifi && !comm.starts_with("napi/mtk_eth-") {
                continue;
            }
            let status = self.read(format!("/proc/{pid}/status")).unwrap_or_default();
            add_all(
                if of_wifi { &mut wifi } else { &mut ethernet },
                core_model::cpus_allowed(&status),
            );
            if !of_wifi && self.policy(&pid) > 0 {
                realtime = true;
            }
        }
        for dev in self.root.list("/sys/class/net") {
            if self.wired(&dev) || self.dsa_port(&dev) {
                for q in self
                    .root
                    .list(format!("/sys/class/net/{dev}/queues"))
                    .into_iter()
                    .filter(|q| q.starts_with("rx-"))
                {
                    let mask = self
                        .read(format!("/sys/class/net/{dev}/queues/{q}/rps_cpus"))
                        .unwrap_or_default();
                    add_all(&mut rps, cpu_mask(&mask));
                }
            }
        }
        let cpus = core_model::cpu_count(&self.read("/proc/stat").unwrap_or_default());
        for list in [&mut ethernet, &mut wifi, &mut rps] {
            list.sort_unstable();
        }
        json!({ "cpus": cpus, "ethernet": ethernet, "wifi": wifi, "rps": rps, "realtime": realtime })
    }

    /// The CPUs the switch port's first receive queue hands its packets to;
    /// `None` without such a port.
    fn lan_rps(&self) -> Option<Vec<u32>> {
        let devs = self.root.list("/sys/class/net");
        let rx0 = |d: &str| {
            cpu_mask(
                &self
                    .read(format!("/sys/class/net/{d}/queues/rx-0/rps_cpus"))
                    .unwrap_or_default(),
            )
        };
        let dev = devs.iter().find(|d| {
            let p = format!("/sys/class/net/{d}");
            self.root.exists(format!("{p}/dsa"))
                && self
                    .root
                    .link_target(format!("{p}/device/driver"))
                    .is_some()
        })?;
        if self.flag("/sys/module/mtk_eth/parameters/dsa_gro") == Some(true)
            && let Some(port) = devs.iter().find(|port| {
                self.root
                    .exists(format!("/sys/class/net/{port}/lower_{dev}"))
            })
        {
            return Some(rx0(port));
        }
        Some(rx0(dev))
    }

    /// The drivers' latency settings as they are now.
    fn knobs(&self) -> Value {
        let eth = |p: &str| format!("/sys/module/mtk_eth/parameters/{p}");
        let cake = |p: &str| format!("/sys/module/sch_cake/parameters/{p}");
        let mt76 = |p: &str| format!("/sys/module/mt76_connac_lib/parameters/{p}");
        json!({
            "rx_delay": self.param(&eth("rx_dim_max_us")),
            "rx_dim_per_ring": self.flag(&eth("rx_dim_per_ring")),
            "qdma_tx_dim": self.flag(&eth("qdma_tx_dim")),
            "lan_rps": self.lan_rps(),
            "pdma_stag": self.flag(&eth("pdma_stag")),
            "dsa_gro": self.flag(&eth("dsa_gro")),
            "cake_drop_one_segment": self.flag(&cake("drop_one_segment")),
            "cake_sparse_ahead": self.param(&cake("sparse_ahead_us")),
            "cake_one_segment_drops": self.param(&cake("one_segment_drops")),
            "cake_ecn": self.param(&cake("ecn_fail_count")),
            "cake_l4s": self.param(&cake("l4s_ramp")),
            "cake_loaded": self.root.exists("/sys/module/sch_cake"),
            "ifb_direct": self.flag("/sys/module/ifb/parameters/direct_xmit"),
            "ifb_loaded": self.root.exists("/sys/module/ifb"),
            "wifi_retries": self.param(&mt76("data_tx_count")),
            "wifi_vo_aggr": self.flag(&mt76("vo_aggr")),
            // Keep the boot request separate. A fallback must not prompt a reboot.
            "wifi_indexed_tokens": self.flag("/sys/module/mt7915e/parameters/indexed_tokens"),
            "defer_udp": self.flag("/sys/module/bridge/parameters/defer_udp"),
            "wifi_fdb": self.flag("/sys/module/bridge/parameters/wifi_fdb"),
            "cached_xmit": self.flag("/sys/module/neighbour/parameters/cached_xmit"),
            "upload_hash": self.flag("/sys/module/nf_flow_table/parameters/upload_hash"),
            "tx_segments": self.flag("/sys/module/mac80211/parameters/tx_segments"),
        })
    }

    /// Hardware offloading with WED (`wed status`).
    async fn wed(&self) -> Value {
        let status = self.run("/usr/libexec/milkflint/wed", &["status"]).await;
        let mut kv = Map::new();
        for line in uc::trim(&status).split('\n') {
            if let Some((k, v)) = line.split_once('=')
                && !k.is_empty()
                && k.bytes().all(|b| b.is_ascii_lowercase())
            {
                let _: Option<Value> = kv.insert(k.to_owned(), json!(v));
            }
        }
        let s = |k: &str| kv.get(k).and_then(Value::as_str);
        json!({
            "wanted": s("wanted") == Some("1"),
            "loaded": match s("loaded") { Some("Y") => Some(true), Some("N") => Some(false), _ => None },
            "active": s("active") == Some("1"),
        })
    }

    fn kernel(&self) -> Value {
        let mut hz = milkflint_core::lock(&self.hz);
        if hz.is_none() {
            *hz = tick_rate(&self.read("/proc/timer_list").unwrap_or_default());
        }
        let known = *hz;
        drop(hz);
        // whether the threads' waits are recorded (SCHED_INFO)
        json!({ "hz": known, "waits": self.root.exists("/proc/self/schedstat") })
    }

    async fn status(&self) -> Value {
        let (radios, tx_tokens) = self.wifi();
        let steering = self.steering();
        let gro = self.gro().await;
        let kernel = self.kernel();
        let knobs = self.knobs();
        let wed = self.wed().await;
        json!({ "radios": radios, "tx_tokens": tx_tokens, "steering": steering, "gro": gro, "kernel": kernel, "knobs": knobs, "wed": wed })
    }
}

/// `milkflint.tuning`.
pub fn objects_with<R: Runner + 'static>(root: Root, runner: R) -> Vec<Object> {
    let tuning = Arc::new(Tuning {
        root,
        runner,
        hz: Mutex::new(None),
    });
    vec![Object::new("milkflint.tuning").method_on(
        &tuning,
        "status",
        NO_ARGS,
        |t, _, ()| async move { Ok::<_, HandlerError>(t.status().await) },
    )]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Root::system(), SystemRunner)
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
    use proptest::prelude::*;

    #[test]
    fn indexed_tokens_reports_the_loaded_request() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let tuning = Tuning {
            root: Root::at(dir.path()),
            runner: milkflint_sys::FakeRunner::default(),
            hz: Mutex::new(None),
        };
        let params = tuning.root.path("/sys/module/mt7915e/parameters");
        std::fs::create_dir_all(&params)?;
        let key = "wifi_indexed_tokens";
        assert_eq!(tuning.knobs().get(key), Some(&Value::Null));
        std::fs::write(params.join("wed_enable"), "Y\n")?;
        for (loaded, want) in [
            ("N\n", json!(false)),
            ("Y\n", json!(true)),
            ("?", Value::Null),
        ] {
            std::fs::write(params.join("indexed_tokens"), loaded)?;
            assert_eq!(tuning.knobs().get(key), Some(&want));
        }
        Ok(())
    }

    #[test]
    fn token_mode_is_independent_of_the_boot_request_and_aql() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let tuning = Tuning {
            root: Root::at(dir.path()),
            runner: milkflint_sys::FakeRunner::default(),
            hz: Mutex::new(None),
        };
        let base = tuning.root.path("/sys/kernel/debug/ieee80211");
        let params = tuning.root.path("/sys/module/mt7915e/parameters");
        std::fs::create_dir_all(&params)?;
        std::fs::write(params.join("indexed_tokens"), "Y\n")?;
        assert_eq!(tuning.wifi().1, None);
        for name in ["phy0", "phy1"] {
            std::fs::create_dir_all(base.join(name).join("mt76"))?;
        }
        let first = base.join("phy0/mt76/tx_tokens");
        std::fs::write(&first, "mode unknown\nreason disabled\n")?;
        assert_eq!(tuning.wifi().1, None);
        for reason in [
            "allocation failed",
            "unsupported token range",
            "WED active",
            "disabled",
        ] {
            std::fs::write(
                base.join("phy1/mt76/tx_tokens"),
                format!("mode idr\nreason {reason}\nin_use 5\n"),
            )?;
            assert_eq!(
                tuning.wifi(),
                (vec![], Some(json!({"mode":"idr", "reason":reason})))
            );
            assert_eq!(
                tuning.knobs().get("wifi_indexed_tokens"),
                Some(&json!(true))
            );
        }
        std::fs::write(first, "mode indexed\nreason in use\n")?;
        assert_eq!(
            tuning.wifi().1,
            Some(json!({"mode":"indexed", "reason":"in use"}))
        );
        Ok(())
    }

    #[test]
    fn forwarding_reports_each_module_parameter_independently() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let tuning = Tuning {
            root: Root::at(dir.path()),
            runner: milkflint_sys::FakeRunner::default(),
            hz: Mutex::new(None),
        };
        for (module, key) in [
            ("bridge", "defer_udp"),
            ("bridge", "wifi_fdb"),
            ("neighbour", "cached_xmit"),
            ("nf_flow_table", "upload_hash"),
            ("mac80211", "tx_segments"),
        ] {
            let params = tuning.root.path(format!("/sys/module/{module}/parameters"));
            std::fs::create_dir_all(&params)?;
            assert_eq!(tuning.knobs().get(key), Some(&Value::Null));
            for (raw, want) in [
                ("Y\n", json!(true)),
                ("N\n", json!(false)),
                ("?", Value::Null),
            ] {
                std::fs::write(params.join(key), raw)?;
                assert_eq!(tuning.knobs().get(key), Some(&want));
            }
        }
        Ok(())
    }

    #[test]
    fn cpus() {
        assert_eq!(cpu_list("0-2,5\n"), [0, 1, 2, 5]);
        assert_eq!(cpu_list("x,3-1,7"), [7]);
        assert_eq!(cpu_mask("e\n"), [1, 2, 3]);
        assert_eq!(cpu_mask("1,00000001"), [0, 32]);
        assert_eq!(cpu_mask(""), Vec::<u32>::new());
        let mut set = vec![2];
        add_all(&mut set, vec![1, 2, 3]);
        assert_eq!(set, [2, 1, 3]);
    }

    #[test]
    fn readers() {
        assert_eq!(param_text("250\n"), Some(json!(250)));
        assert_eq!(param_text("-1"), None);
        assert_eq!(
            (flag_text("Y\n"), flag_text("0"), flag_text("x")),
            (Some(true), Some(false), None)
        );
        let k = "Features for eth1:\ngeneric-receive-offload: on\nrx-gro-list: off [fixed]\n";
        assert_eq!(ethtool_feature(k, "generic-receive-offload"), Some(true));
        assert_eq!(ethtool_feature(k, "rx-gro-list"), Some(false));
        assert_eq!(ethtool_feature(k, "rx-udp-gro-forwarding"), None);
        assert_eq!(gro_max_size("x gro_max_size 65536 gso"), Some(json!(65536)));
        assert_eq!(
            aql_be("AC AQL limit low AQL limit high\nVO 5000 12000\nBE\t5000\t12000\n"),
            Some((json!(5000), json!(12000)))
        );
        assert_eq!(aql_be("BE 1 2"), None, "not on the first line");
        let tl = "Timer List Version: v0.9\nnow at 400000000000 nsecs\n\njiffies: 4294997296\n";
        assert_eq!(tick_rate(tl), Some(300));
        assert_eq!(
            tick_rate("x\nnow at 310000000000 nsecs\njiffies: 1\n"),
            None,
            "too close to 300 s"
        );
    }

    proptest! {
        #[test]
        fn any_text_never_panics(s in "[ -~\t\n]{0,200}") {
            let _ = (cpu_list(&s), cpu_mask(&s), aql_be(&s), tick_rate(&s), ethtool_feature(&s, "x"), gro_max_size(&s));
        }
    }
}
