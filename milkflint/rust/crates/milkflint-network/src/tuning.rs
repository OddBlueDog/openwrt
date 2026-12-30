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

use milkflint_core::names::digits;
use milkflint_core::{uc, uc_sort};
use milkflint_sys::{Cmd, Host, Runner, SystemRunner};
use milkflint_ubus::{HandlerError, NO_ARGS, Object};
use serde_json::{Map, Value, json};

use crate::core_stats::model as core_model;
use crate::core_stats::service::{Sys, ethernet_irq_cpus};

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
    digits(v).then(|| uc::to_number(v).to_json()).flatten()
}

/// `Y`/`1` on, `N`/`0` off, anything else none.
pub fn flag_text(v: &str) -> Option<bool> {
    match uc::trim(v) {
        "Y" | "1" => Some(true),
        "N" | "0" => Some(false),
        _ => None,
    }
}

/// A text's `key=value` words (`/^([a-z]+)=(.*)$/`), the last of a key
/// counting.
fn words_kv(text: &str) -> Map<String, Value> {
    let mut kv = Map::new();
    for w in text.split_whitespace() {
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

/// `aql_txq_limit`'s best-effort line: `BE`, its low and its high limit.
pub fn aql_be(text: &str) -> Option<(Value, Value)> {
    text.split('\n').skip(1).find_map(|line| {
        let mut words = line.split_whitespace();
        if words.next()? != "BE" {
            return None;
        }
        Some((param_text(words.next()?)?, param_text(words.next()?)?))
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
struct Tuning<R = SystemRunner> {
    sys: Sys<R>,
    /// The tick rate once known: it doesn't change.
    hz: Mutex<Option<i64>>,
}

impl<R> std::ops::Deref for Tuning<R> {
    type Target = Sys<R>;

    fn deref(&self) -> &Self::Target {
        &self.sys
    }
}

impl<R: Runner> Tuning<R> {
    const fn new(host: Host<R>) -> Self {
        Self {
            sys: Sys(host),
            hz: Mutex::new(None),
        }
    }

    /// A tool's output, empty when it couldn't run. `gro` and `wed` run
    /// programs of their own, so they get a little longer than most.
    async fn text(&self, program: &str, args: &[&str]) -> String {
        let cmd = Cmd::new(program)
            .args(args)
            .timeout(Duration::from_secs(15));
        let out = self.run(cmd).await;
        out.map_or_else(String::new, |o| o.stdout_text())
    }

    fn param(&self, path: &str) -> Option<Value> {
        param_text(&self.read(path)?)
    }

    fn flag(&self, path: &str) -> Option<bool> {
        flag_text(&self.read(path)?)
    }

    /// The internet port's GRO: what the settings resolve to, and what the
    /// port does now.
    async fn gro(&self) -> Vec<Value> {
        let show = self.text("/usr/libexec/milkflint/gro", &["show"]).await;
        let mut out = Vec::new();
        for line in show.lines() {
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
            let features = self.text("/usr/sbin/ethtool", &["-k", dev]).await;
            let link = self
                .text("/sbin/ip", &["-d", "link", "show", "dev", dev])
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
            .filter(|p| p.strip_prefix("phy").is_some_and(digits))
            .collect();
        let n = |p: &String| {
            uc::to_number(p.get(3..).unwrap_or_default())
                .as_i64()
                .unwrap_or(0)
        };
        uc_sort::sort_by(&mut phys, |a, b| n(a).cmp(&n(b)));
        let tokens = phys.iter().find_map(|phy| {
            let text = self.read(&format!("/sys/kernel/debug/ieee80211/{phy}/mt76/tx_tokens"))?;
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
                    &self.read(&format!("/sys/kernel/debug/ieee80211/{phy}/aql_txq_limit"))?,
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

    /// Where the network work runs. The Ethernet's is its NAPI threads'
    /// CPUs, or with none its interrupts': `softirq` says which.
    fn steering(&self) -> Value {
        let (mut ethernet, mut wifi, mut rps) = (Vec::new(), Vec::new(), Vec::new());
        let mut threaded = false;
        for pid in self.pids() {
            let comm = self.read_or_empty(&format!("/proc/{pid}/comm"));
            let of_wifi = core_model::is_wifi_thread(&comm);
            if !of_wifi && !comm.starts_with("napi/mtk_eth-") {
                continue;
            }
            let status = self.read_or_empty(&format!("/proc/{pid}/status"));
            add_all(
                if of_wifi { &mut wifi } else { &mut ethernet },
                core_model::cpus_allowed(&status),
            );
            threaded |= !of_wifi;
        }
        for dev in self.root.list("/sys/class/net") {
            if self.wired(&dev) || self.dsa_port(&dev) {
                for q in self.queues(&dev, "rx-") {
                    add_all(&mut rps, self.queue_cpus(&dev, &q, "rps_cpus"));
                }
            }
        }
        if !threaded {
            ethernet = ethernet_irq_cpus(&self.root);
        }
        let softirq = !threaded && !ethernet.is_empty();
        let cpus = core_model::cpu_count(&self.read_or_empty("/proc/stat"));
        for list in [&mut ethernet, &mut wifi, &mut rps] {
            list.sort_unstable();
        }
        json!({ "cpus": cpus, "ethernet": ethernet, "wifi": wifi, "rps": rps, "softirq": softirq })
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
            "pdma_stag": self.flag(&eth("pdma_stag")),
            "cake_sparse_ahead": self.param(&cake("sparse_ahead_us")),
            "cake_wake_slack": self.param(&cake("wake_slack_us")),
            "ifb_direct": self.flag("/sys/module/ifb/parameters/direct_xmit"),
            "cake_ecn": self.param(&cake("ecn_fail_count")),
            "cake_l4s": self.param(&cake("l4s_ramp")),
            "cake_loaded": self.root.exists("/sys/module/sch_cake"),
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
        let kv = words_kv(&self.text("/usr/libexec/milkflint/wed", &["status"]).await);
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
            *hz = tick_rate(&self.read_or_empty("/proc/timer_list"));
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
pub fn objects_with<R: Runner + 'static>(host: Host<R>) -> Vec<Object> {
    let tuning = Arc::new(Tuning::new(host));
    vec![Object::new("milkflint.tuning").method_on(
        &tuning,
        "status",
        NO_ARGS,
        |t, _, ()| async move { Ok::<_, HandlerError>(t.status().await) },
    )]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Host::system())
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
    use crate::tests::write;
    use milkflint_sys::{FakeClock, FakeRunner, Output, Root};
    use milkflint_ubus::testing::Served;
    use proptest::prelude::*;
    use std::fmt::Write as _;

    #[test]
    fn indexed_tokens_reports_the_loaded_request() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let tuning = tuning_at(&dir);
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
        let tuning = tuning_at(&dir);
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
        let tuning = tuning_at(&dir);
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

    /// The MT7986's interrupts (four rings, send-done, the Wi-Fi chip's),
    /// each on the CPUs given for it.
    fn interrupts(root: &Root, cpus: &[(i64, &str)]) -> std::io::Result<()> {
        let mut text = String::from("           CPU0       CPU1       CPU2       CPU3\n");
        for (n, (gic, list)) in cpus.iter().enumerate() {
            let name = if *gic == 245 {
                "mt7915e"
            } else {
                "15100000.ethernet"
            };
            let _: std::fmt::Result = writeln!(
                text,
                "{:>3}:  5  0  0  0  GICv3 {gic} Level     {name}",
                n + 100
            );
            let dir = root.path(format!("/proc/irq/{}", n + 100));
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join("effective_affinity_list"), format!("{list}\n"))?;
        }
        std::fs::create_dir_all(root.path("/proc"))?;
        std::fs::write(root.path("/proc/interrupts"), text)?;
        std::fs::write(
            root.path("/proc/stat"),
            "cpu 1\ncpu0 1\ncpu1 1\ncpu2 1\ncpu3 1\n",
        )
    }

    fn a_thread(root: &Root, pid: u32, comm: &str, cpus: &str) -> std::io::Result<()> {
        let dir = root.path(format!("/proc/{pid}"));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("comm"), format!("{comm}\n"))?;
        std::fs::write(
            dir.join("status"),
            format!("Name:\tx\nCpus_allowed_list:\t{cpus}\n"),
        )
    }

    fn tuning_at(dir: &tempfile::TempDir) -> Tuning<FakeRunner> {
        let root = Root::at(dir.path());
        Tuning::new(Host::new(root, FakeRunner::new(), FakeClock::new(0)))
    }

    const SPREAD: [(i64, &str); 6] = [
        (221, "0"),
        (222, "1"),
        (223, "2"),
        (224, "3"),
        (229, "0"),
        (245, "0"),
    ];

    #[test]
    fn steering_of_an_ethernet_in_softirq_is_its_interrupts() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let tuning = tuning_at(&dir);
        interrupts(&tuning.root, &SPREAD)?;
        a_thread(&tuning.root, 200, "napi/phy0-1", "2-3")?;
        a_thread(&tuning.root, 201, "mt76-tx phy0", "2-3")?;
        assert_eq!(
            tuning.steering(),
            json!({ "cpus": 4, "ethernet": [0, 1, 2, 3], "wifi": [2, 3], "rps": [], "softirq": true })
        );
        // the RPS layout: all of them on CPU 0; the Wi-Fi's interrupt isn't one
        let on_one: Vec<(i64, &str)> = SPREAD
            .iter()
            .map(|(gic, _)| (*gic, if *gic == 245 { "3" } else { "0" }))
            .collect();
        interrupts(&tuning.root, &on_one)?;
        assert_eq!(tuning.steering().get("ethernet"), Some(&json!([0])));
        Ok(())
    }

    #[test]
    fn steering_of_a_threaded_ethernet_is_its_threads() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let tuning = tuning_at(&dir);
        interrupts(&tuning.root, &SPREAD)?;
        a_thread(&tuning.root, 300, "napi/mtk_eth-6", "1")?;
        a_thread(&tuning.root, 301, "napi/mtk_eth-7", "3")?;
        a_thread(&tuning.root, 302, "dnsmasq", "2")?;
        let v = tuning.steering();
        assert_eq!(v.get("ethernet"), Some(&json!([1, 3])));
        assert_eq!(v.get("softirq"), Some(&json!(false)));
        Ok(())
    }

    #[test]
    fn steering_without_a_frame_engine_isnt_softirq() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let tuning = tuning_at(&dir);
        // a VM: no /proc/interrupts line of its, or no file at all
        let empty = json!({ "cpus": 0, "ethernet": [], "wifi": [], "rps": [], "softirq": false });
        assert_eq!(tuning.steering(), empty);
        interrupts(&tuning.root, &[(245, "0")])?;
        let v = tuning.steering();
        assert_eq!(v.get("ethernet"), Some(&json!([])));
        assert_eq!(v.get("softirq"), Some(&json!(false)));
        Ok(())
    }

    /// The page's one call, on a router with `files` and these programs.
    async fn status(files: &[(&str, &str)], runner: FakeRunner) -> Value {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for (path, text) in files {
            write(&root, path, text);
        }
        std::fs::create_dir_all(root.path("/sys/class/net/lan1/lower_eth0")).unwrap();
        std::os::unix::fs::symlink(
            "mtk_soc_eth",
            root.path("/sys/class/net/eth1/device/driver"),
        )
        .unwrap();
        let host = Host::new(root, runner, FakeClock::new(0));
        let served = Served::new(objects_with(host)).await.unwrap();
        // the second time from what is kept
        let first = served.call("milkflint.tuning", "status", json!({})).await;
        assert!(first.is_ok());
        let again = served.call("milkflint.tuning", "status", json!({})).await;
        assert_eq!(first.as_ref().unwrap()["kernel"], again.unwrap()["kernel"]);
        first.unwrap()
    }

    #[tokio::test]
    async fn the_page_sees_what_the_router_does_now() {
        let features = "Features for eth1:\ngeneric-receive-offload: on\nrx-gro-list: off\n\
                        rx-udp-gro-forwarding: maybe\n";
        let runner = FakeRunner::new()
            .answer(
                "/usr/libexec/milkflint/gro show",
                Output::ok(
                    "dev=eth1 mode=auto auto=list udp=1 max=16384 whole=0 offload=1\n\
                     dev=../x mode=off\nmode=off\n",
                ),
            )
            .answer("/usr/sbin/ethtool -k eth1", Output::ok(features))
            .answer(
                "/sbin/ip -d link show dev eth1",
                Output::ok("2: eth1: <UP> gro_max_size x gso_max_size 1 gro_max_size 65536 \n"),
            )
            .answer(
                "/usr/libexec/milkflint/wed status",
                Output::ok("wanted=1\nloaded=Y\nactive=0\n"),
            );
        let limits = "AC AQL limit low AQL limit high\nVO 5000 5000\nBE 1500 6000\nBK 1 2\n";
        let files = [
            ("/sys/kernel/debug/ieee80211/phy1/aql_txq_limit", limits),
            ("/sys/kernel/debug/ieee80211/phy1/aql_threshold", "24000\n"),
            // no best-effort line
            (
                "/sys/kernel/debug/ieee80211/phy0/aql_txq_limit",
                "AC\nVO 1 2\n",
            ),
            ("/sys/class/net/eth1/device/x", ""),
            ("/sys/class/net/eth1/queues/rx-0/rps_cpus", "4\n"),
            ("/sys/class/net/eth0/dsa/tagging", "mtk\n"),
            ("/sys/class/net/eth0/queues/rx-0/rps_cpus", "1\n"),
            ("/sys/class/net/lan1/queues/rx-0/rps_cpus", "6\n"),
            ("/sys/class/net/lan1/queues/tx-0/xps_cpus", "8\n"),
            // Wi-Fi isn't a wired port
            ("/sys/class/net/phy0-ap0/phy80211/name", "phy0\n"),
            ("/sys/class/net/phy0-ap0/queues/rx-0/rps_cpus", "8\n"),
            (
                "/proc/timer_list",
                "v\nnow at 400000000000 nsecs\njiffies: 4294977296\n",
            ),
            ("/proc/self/schedstat", ""),
            ("/sys/module/sch_cake/parameters/sparse_ahead_us", "250\n"),
            ("/sys/module/sch_cake/parameters/wake_slack_us", "300\n"),
            ("/sys/module/ifb/parameters/direct_xmit", "Y\n"),
        ];
        let s = status(&files, runner.clone()).await;
        // they may take longer than most programs get
        let patient = |c: &Cmd| format!("{c:?}").contains("timeout: 15s");
        assert!(runner.seen().iter().all(patient));
        assert_eq!(
            s["gro"],
            json!([{ "dev": "eth1", "mode": "auto", "auto": "list", "udp": true, "max": 16384, "whole": false,
                "offload": true, "now": { "gro": true, "list": false, "udp": null, "max": 65536 } }])
        );
        assert_eq!(
            s["radios"],
            json!([{ "phy": "phy1", "low": 1500, "high": 6000, "threshold": 24000 }])
        );
        assert_eq!(s["steering"]["rps"], json!([1, 2]));
        assert_eq!(s["kernel"], json!({ "hz": 100, "waits": true }));
        assert_eq!(
            s["wed"],
            json!({ "wanted": true, "loaded": true, "active": false })
        );
        assert_eq!(
            (
                &s["knobs"]["cake_loaded"],
                &s["knobs"]["cake_sparse_ahead"],
                &s["knobs"]["cake_wake_slack"],
                &s["knobs"]["ifb_direct"],
                &s["knobs"]["cake_ecn"]
            ),
            (
                &json!(true),
                &json!(250),
                &json!(300),
                &json!(true),
                &Value::Null
            )
        );
    }

    #[tokio::test]
    async fn without_the_tools_or_the_drivers_nothing_is_claimed() {
        let files = [("/sys/class/net/eth1/device/x", "")];
        let s = status(&files, FakeRunner::new()).await;
        assert_eq!((&s["gro"], &s["radios"]), (&json!([]), &json!([])));
        assert_eq!(s["kernel"], json!({ "hz": null, "waits": false }));
        assert_eq!(
            s["wed"],
            json!({ "wanted": false, "loaded": null, "active": false })
        );
        assert_eq!(s["knobs"]["cake_loaded"], false);
        assert_eq!(s["knobs"]["ifb_direct"], Value::Null);
        let runner =
            FakeRunner::new().answer("/usr/libexec/milkflint/wed", Output::ok("loaded=N\n"));
        assert_eq!(status(&files, runner).await["wed"]["loaded"], false);
    }

    #[test]
    fn the_switches_that_are_gone_arent_reported() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let knobs = tuning_at(&dir).knobs();
        for gone in ["lan_rps", "dsa_gro"] {
            assert_eq!(knobs.get(gone), None, "{gone}");
        }
        assert_eq!(knobs.get("pdma_stag"), Some(&Value::Null));
        Ok(())
    }

    #[test]
    fn cpus_are_listed_once() {
        let mut set = vec![2];
        add_all(&mut set, vec![1, 2, 3]);
        assert_eq!(set, [2, 1, 3]);
    }

    #[test]
    fn readers() {
        let kv = words_kv("a wed=1 WED=2 =3 wed=4=5 slow=\n");
        assert_eq!(Value::Object(kv), json!({ "wed": "4=5", "slow": "" }));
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
        assert_eq!(tick_rate("x\nnow at nsecs\njiffies: 5\n"), None);
        let odd = "x\nnow at 400000000000 nsecs\njiffies: 4294967296\n";
        assert_eq!(tick_rate(odd), None, "no kernel's rate");
    }

    proptest! {
        #[test]
        fn any_text_never_panics(s in "[ -~\t\n]{0,200}") {
            let _ = (core_model::cpu_list(&s), core_model::cpu_mask(&s), aql_be(&s), tick_rate(&s), ethtool_feature(&s, "x"), gro_max_size(&s));
        }
    }
}
