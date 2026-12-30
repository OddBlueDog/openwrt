//! The keeper's debug log: the counters every interval, and a snapshot of
//! every hop when the internet, DNS or a device stops.

use std::collections::HashMap;

use milkflint_sys::{Cmd, Output, Root, Runner, uci::Uci};
use serde_json::{Value, json};

use super::super::model::cake::{Cake, cake_now, cake_text, qdiscs, tc_line};
use super::super::model::debug::{
    Bql, Wan, aql_parts, bql_text, busiest, cpu_text, cpu_times, ethtool_nonzero, gateway_text,
    if_counts, if_text, irq_counts, irq_text, is_net_thread, link_speed, proc_time, resources,
    service_label, softirq_text, softirqs, softnet, softnet_now, softnet_text, wan_of, wan_text,
    xmit_queues,
};
use super::super::model::fmt::{int, int_of, lines_of, number, span, trim};
use super::super::model::read;
use super::DMESG;
use super::keeper::{DEBUGFS, Keeper, Slow, Tick};
use super::sample::{CALL, ETHTOOL};

/// tc.
const TC: &str = "/sbin/tc";
/// The services a dropout could come from.
const SERVICES: [&str; 4] = ["network", "wpad", "dnsmasq", "dnsproxy"];

/// `${n}` of an int that may be NaN (`None`).
fn nan_text(n: Option<i64>) -> String {
    n.map_or_else(|| "NaN".to_owned(), |v| v.to_string())
}

impl<R: Runner + 'static> Keeper<R> {
    pub(crate) fn bytes_of(&self, path: &str) -> Vec<u8> {
        self.env
            .root
            .read_bytes(path)
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// `int(trim(readfile(path) ?? '0'))`.
    fn int_file(&self, path: &str) -> Option<i64> {
        self.env
            .root
            .read_bytes(path)
            .ok()
            .flatten()
            .map_or(Some(0), |t| int_of(trim(&t)))
    }

    /// The processes' directories: `/proc/[0-9]*`, sorted.
    fn pids(&self) -> Vec<String> {
        self.env
            .root
            .list("/proc")
            .into_iter()
            .filter(|d| d.bytes().next().is_some_and(|b| b.is_ascii_digit()))
            .collect()
    }

    /// The threads that move packets (their pids change when the driver
    /// loads again).
    fn find_net_threads(&mut self) {
        self.net_threads = self
            .pids()
            .into_iter()
            .filter(|pid| is_net_thread(trim(&self.bytes_of(&format!("/proc/{pid}/comm")))))
            .collect();
    }

    fn proc_times(&self, pids: &[String]) -> Vec<(String, (String, i64))> {
        pids.iter()
            .filter_map(|pid| {
                proc_time(&self.bytes_of(&format!("/proc/{pid}/stat"))).map(|t| (pid.clone(), t))
            })
            .collect()
    }

    fn read_tick(&self, pids: &[String]) -> Tick {
        Tick {
            t: self.mono(),
            cpu: cpu_times(&self.bytes_of("/proc/stat")),
            irq: irq_counts(&self.bytes_of("/proc/interrupts")),
            thr: self.proc_times(pids),
            sn: softnet(&self.bytes_of("/proc/net/softnet_stat")),
            ifs: if_counts(&self.bytes_of("/proc/net/dev"), &self.wan, &self.ifb),
        }
    }

    /// The WAN port's transmit queues, numbered (read once).
    fn wan_queues(&mut self) -> Vec<String> {
        if self.eth_queues.is_none() {
            let base = format!("/sys/class/net/{}/queues", self.wan);
            let mut qs: Vec<String> = self
                .env
                .root
                .list(&base)
                .into_iter()
                .filter(|q| q.starts_with("tx-"))
                .map(|q| format!("{base}/{q}"))
                .collect();
            let n = |q: &String| {
                q.find("tx-")
                    .and_then(|i| {
                        int_of(q.get(i.saturating_add(3)..).unwrap_or_default().as_bytes())
                    })
                    .unwrap_or(0)
            };
            milkflint_core::uc_sort::sort_by(&mut qs, |a, b| n(a).cmp(&n(b)));
            self.eth_queues = Some(qs);
        }
        self.eth_queues.clone().unwrap_or_default()
    }

    /// The bytes the driver has taken and not yet sent, per queue (BQL).
    fn bql_text(&mut self) -> String {
        let qs: Vec<Bql> = self
            .wan_queues()
            .iter()
            .map(|q| {
                let name = q
                    .find("tx-")
                    .and_then(|i| q.get(i..))
                    .unwrap_or_default()
                    .to_owned();
                let inflight = self.int_file(&format!("{q}/byte_queue_limits/inflight"));
                let limit = self
                    .env
                    .root
                    .read_bytes(format!("{q}/byte_queue_limits/limit"))
                    .ok()
                    .flatten()
                    .map_or_else(
                        || "?".to_owned(),
                        |t| String::from_utf8_lossy(trim(&t)).into_owned(),
                    );
                (name, inflight, limit)
            })
            .collect();
        bql_text(&qs)
    }

    /// The netdev watchdog's timeouts on the WAN port (NaN: `None`).
    fn tx_timeouts(&mut self) -> Option<i64> {
        self.wan_queues()
            .iter()
            .map(|q| self.int_file(&format!("{q}/tx_timeout")))
            .try_fold(0_i64, |n, v| v.map(|v| n.saturating_add(v)))
    }

    /// `wan`, `wan6`, plus any enabled Multi-WAN (`mwan3`) or `mfwan_lan*`
    /// interfaces: up, and for how long; what `before` said when netifd
    /// doesn't answer.
    async fn wan_status(&self, conn: bool, before: Option<&[(String, Wan)]>) -> Vec<(String, Wan)> {
        let mut out = Vec::new();
        for w in tracked_wan_interfaces(&self.env.root) {
            let s: Option<Value> = if conn {
                self.env
                    .bus
                    .call_with_timeout(
                        &format!("network.interface.{w}"),
                        "status",
                        &json!({}),
                        CALL,
                    )
                    .await
                    .ok()
            } else {
                None
            };
            match s {
                Some(s) => out.push((w, wan_of(&s))),
                None => {
                    if let Some((_, was)) = before.and_then(|b| b.iter().find(|(k, _)| *k == w)) {
                        out.push((w, *was));
                    }
                }
            }
        }
        out
    }

    /// procd's instances of the services, by `<service>/<instance>`: their
    /// pid, or 0 while not running; what `before` said for a service when
    /// procd doesn't answer.
    async fn service_pids(
        &self,
        conn: bool,
        before: Option<&[(String, i64)]>,
    ) -> Vec<(String, i64)> {
        let mut out: Vec<(String, i64)> = Vec::new();
        for name in SERVICES {
            let s: Option<Value> = if conn {
                self.env
                    .bus
                    .call_with_timeout("service", "list", &json!({ "name": name }), CALL)
                    .await
                    .ok()
            } else {
                None
            };
            let Some(s) = s else {
                let prefix = format!("{name}/");
                for (k, pid) in before.unwrap_or_default() {
                    if k.starts_with(&prefix) {
                        out.push((k.clone(), *pid));
                    }
                }
                continue;
            };
            if let Some(insts) = s
                .get(name)
                .and_then(|v| v.get("instances"))
                .and_then(Value::as_object)
            {
                for (inst, i) in insts {
                    let running = milkflint_core::uc::truthy(i.get("running"));
                    let pid = if running {
                        int(number(i.get("pid")))
                    } else {
                        0
                    };
                    out.push((format!("{name}/{inst}"), pid));
                }
            }
        }
        out
    }

    /// Every interval: the load and the packets at each hop, CAKE; once a
    /// minute the ceilings, the WAN port's link, the WAN, the services.
    pub(crate) async fn counters(&mut self, conn: bool, minute: bool) {
        if minute {
            self.find_net_threads();
        }
        let threads = self.net_threads.clone();
        let now = self.read_tick(&threads);
        // One dump includes queues on PPPoE, VLANs and bridges too.
        let mut job = vec![(
            "queues".to_owned(),
            Cmd::new(TC).args(["-s", "-j", "qdisc", "show"]),
        )];
        if minute {
            job.push(("link".to_owned(), Cmd::new(ETHTOOL).arg(self.wan.as_str())));
        }
        let sections = self.bounded(job, 2000).await;
        let cake = sections
            .as_ref()
            .and_then(|found| found.get("queues"))
            .filter(|tc| tc.success() && !tc.truncated)
            .and_then(|tc| cake_now(&tc.stdout, [&self.wan, &self.ifb]));
        if let Some(before) = self.cnt.replace(now.clone()) {
            self.tick_lines(&before, &now, cake.as_ref());
            if sections.is_some() && cake.is_none() {
                self.debug_line(
                    "info",
                    "counters",
                    "cake: status unavailable (couldn't read tc queues)",
                );
            }
        }
        if let Some(mut c) = cake {
            self.qdisc_lines(&c);
            c.set_t(now.t);
            self.cake_prev = Some(c);
        }
        if minute {
            self.minute_lines(conn, sections.as_ref()).await;
        }
    }

    /// The load, CAKE and the packets since the last tick.
    fn tick_lines(&mut self, before: &Tick, now: &Tick, cake: Option<&Cake>) {
        let window = (now.t - before.t).max(1e-6);
        let mut text = format!("cpu: {}", cpu_text(&before.cpu, &now.cpu));
        let irq = irq_text(&before.irq, &now.irq, window);
        if !irq.is_empty() {
            text.push_str("; irq/s ");
            text.push_str(&irq);
        }
        let thr = busiest(&before.thr, &now.thr, window, 8);
        text.push_str("; threads ");
        text.push_str(if thr.is_empty() { "all under 1%" } else { &thr });
        let sn = softnet_text(&before.sn, &now.sn);
        let level = if sn.contains("dropped") {
            "warn"
        } else {
            "info"
        };
        if !sn.is_empty() {
            text.push_str("; softnet ");
            text.push_str(&sn);
        }
        self.debug_line(level, "counters", &text);
        if let Some(c) = cake {
            let bql = self.bql_text();
            let since = self.cake_prev.as_ref().map_or(window, |p| now.t - p.t());
            let mut line = format!("cake: {}", cake_text(self.cake_prev.as_ref(), c, since));
            if !bql.is_empty() {
                line.push_str("; bql ");
                line.push_str(&self.wan);
                line.push(' ');
                line.push_str(&bql);
            }
            self.debug_line("info", "counters", &line);
        }
        let pkts = if_text(&before.ifs, &now.ifs, window, &self.wan, &self.ifb);
        self.debug_line("info", "counters", &format!("pkt/s: {pkts}"));
    }

    /// A change of root qdisc can also mean the user switched SQM off.
    fn qdisc_lines(&mut self, c: &Cake) {
        for dev in [self.wan.clone(), self.ifb.clone()] {
            if let Some(prev) = self.cake_prev.as_ref()
                && prev.root(&dev) != c.root(&dev)
            {
                let line = format!(
                    "QDISC {dev}: {} -> {} (queue counters start over)",
                    prev.root(&dev).unwrap_or("none"),
                    c.root(&dev).unwrap_or("none")
                );
                self.debug_line("info", "counters", &line);
            }
        }
    }

    /// Once a minute: the ceilings, the WAN port's link, the WAN, the
    /// services, and what changed since the last minute.
    async fn minute_lines(&mut self, conn: bool, sections: Option<&HashMap<String, Output>>) {
        let slow = self.slow.take();
        let carrier = self.int_file(&format!("/sys/class/net/{}/carrier_changes", self.wan));
        let timeouts = self.tx_timeouts();
        let speed = sections.map_or_else(
            || slow.as_ref().and_then(|w| w.speed.clone()),
            |found| link_speed(found.get("link").map(|o| o.stdout.as_slice())),
        );
        let wan = self
            .wan_status(conn, slow.as_ref().map(|w| w.wan.as_slice()))
            .await;
        let svc = self
            .service_pids(conn, slow.as_ref().map(|w| w.svc.as_slice()))
            .await;
        let cur = Slow {
            carrier,
            timeouts,
            speed,
            wan,
            svc,
        };
        let (level, res) = self.resources();
        let line = format!(
            "res: {res}; {} {}, carrier changes {}, tx timeouts {}; {}",
            self.wan,
            cur.speed.as_deref().unwrap_or("?"),
            nan_text(cur.carrier),
            nan_text(cur.timeouts),
            wan_text(&cur.wan)
        );
        self.debug_line(level, "counters", &line);
        match slow {
            None => self.services_line(&cur),
            Some(was) => {
                self.link_changes(&was, &cur);
                self.wan_changes(&was, &cur);
                self.service_changes(&was, &cur);
            }
        }
        self.slow = Some(cur);
    }

    fn resources(&self) -> (&'static str, String) {
        resources(
            &self.bytes_of("/proc/sys/net/netfilter/nf_conntrack_count"),
            &self.bytes_of("/proc/sys/net/netfilter/nf_conntrack_max"),
            &self.bytes_of("/proc/meminfo"),
        )
    }

    /// The first minute: each service's pid.
    fn services_line(&mut self, cur: &Slow) {
        let mut keys: Vec<&(String, i64)> = cur.svc.iter().collect();
        milkflint_core::uc_sort::sort_by(&mut keys, |a, b| a.0.cmp(&b.0));
        let list: Vec<String> = keys
            .iter()
            .map(|(k, pid)| {
                let state = if *pid == 0 {
                    "not running".to_owned()
                } else {
                    format!("pid {pid}")
                };
                format!("{} {state}", service_label(k))
            })
            .collect();
        self.debug_line(
            "info",
            "counters",
            &format!("services: {}", list.join(", ")),
        );
    }

    /// The WAN port's link and transmit queues.
    fn link_changes(&mut self, was: &Slow, cur: &Slow) {
        let dev = self.wan.clone();
        if was.carrier != cur.carrier {
            let line = format!(
                "LINK {dev} carrier changes {} -> {} (the WAN cable's link went down and up)",
                nan_text(was.carrier),
                nan_text(cur.carrier)
            );
            self.debug_line("warn", "counters", &line);
        }
        if let (Some(a), Some(b)) = (&was.speed, &cur.speed)
            && a != b
        {
            self.debug_line("warn", "counters", &format!("LINK {dev} {a} -> {b}"));
        }
        if let (Some(a), Some(b)) = (was.timeouts, cur.timeouts)
            && b > a
        {
            let line = format!(
                "TX TIMEOUT {dev} +{} (the kernel found a transmit queue stuck and reset it)",
                b.saturating_sub(a)
            );
            self.debug_line("warn", "counters", &line);
        }
    }

    /// wan and wan6 going down, up, or connecting again.
    fn wan_changes(&mut self, was: &Slow, cur: &Slow) {
        for (w, now) in &cur.wan {
            let Some((_, before)) = was.wan.iter().find(|(k, _)| k == w) else {
                continue;
            };
            let line = if before.up && !now.up {
                Some(format!("WAN {w} down (was up {})", span(before.uptime)))
            } else if !before.up && now.up {
                Some(format!("WAN {w} up"))
            } else if now.up && now.uptime < before.uptime {
                Some(format!(
                    "WAN {w} connected again, up {} (was up {})",
                    span(now.uptime),
                    span(before.uptime)
                ))
            } else {
                None
            };
            if let Some(line) = line {
                self.debug_line("warn", "counters", &line);
            }
        }
    }

    /// Services that started again, stopped, or went.
    fn service_changes(&mut self, was: &Slow, cur: &Slow) {
        let before: HashMap<&str, i64> = was.svc.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        for (k, pid) in &cur.svc {
            let label = service_label(k);
            let line = match before.get(k.as_str()) {
                None => Some(format!("RESTART {label}: started, pid {pid}")),
                Some(&old) if old != 0 && *pid == 0 => {
                    Some(format!("STOPPED {label} (was pid {old})"))
                }
                Some(&old) if *pid != 0 && *pid != old => Some(if old == 0 {
                    format!("RESTART {label}: running again, pid {pid}")
                } else {
                    format!("RESTART {label}: pid {old} -> {pid}")
                }),
                Some(_) => None,
            };
            if let Some(line) = line {
                self.debug_line("warn", "counters", &line);
            }
        }
        for (k, old) in &was.svc {
            if !cur.svc.iter().any(|(c, _)| c == k) {
                let line = format!("STOPPED {}: gone (was pid {old})", service_label(k));
                self.debug_line("warn", "counters", &line);
            }
        }
    }

    /// Writes the state of every hop at once into the debug log, at most
    /// once a minute; takes about a second (it measures the load over one).
    pub(crate) async fn snapshot(&mut self, conn: bool, reason: &str) {
        let now = self.now();
        if now >= self.last_snapshot && now.saturating_sub(self.last_snapshot) < 60 {
            return;
        }
        self.last_snapshot = now;
        let when = self.stamp();
        let mut out: Vec<(&'static str, String)> = vec![("warn", format!("---- {reason} ----"))];
        self.flush_snapshot(&when, &mut out);
        self.wifi_line("info", "a snapshot is in the debug log");
        self.snapshot_load(&mut out).await;
        self.flush_snapshot(&when, &mut out);
        self.snapshot_queues(&mut out).await;
        self.snapshot_wifi(&mut out);
        self.snapshot_way_out(conn, &mut out).await;
        out.push(("info", "---- end of snapshot ----".to_owned()));
        self.flush_snapshot(&when, &mut out);
    }

    /// The load over the next second: every process, so a runaway one
    /// shows.
    async fn snapshot_load(&self, out: &mut Vec<(&'static str, String)>) {
        let pids = self.pids();
        let a = self.read_tick(&pids);
        let a_si = softirqs(&self.bytes_of("/proc/softirqs"));
        tokio::time::sleep(self.env.measure).await;
        let b = self.read_tick(&pids);
        let b_si = softirqs(&self.bytes_of("/proc/softirqs"));
        let window = (b.t - a.t).max(1e-6);
        out.push(("info", format!("cpu (1 s): {}", cpu_text(&a.cpu, &b.cpu))));
        out.push((
            "info",
            format!("softirqs/s per cpu: {}", softirq_text(&a_si, &b_si, window)),
        ));
        let top = busiest(&a.thr, &b.thr, window, 12);
        out.push((
            "info",
            format!(
                "busiest (1 s): {}",
                if top.is_empty() {
                    "nothing over 1%"
                } else {
                    &top
                }
            ),
        ));
        let sn = softnet_now(&a.sn, &b.sn, window);
        out.push(("info", format!("softnet (since boot): {sn}")));
        out.push((
            "info",
            format!(
                "pkt/s (1 s): {}",
                if_text(&a.ifs, &b.ifs, window, &self.wan, &self.ifb)
            ),
        ));
    }

    /// The queues: tc, the WAN port's counters and BQL.
    async fn snapshot_queues(&mut self, out: &mut Vec<(&'static str, String)>) {
        let tc = |dev: &str| Cmd::new(TC).args(["-s", "-j", "qdisc", "show", "dev", dev]);
        let job = vec![
            (self.wan.clone(), tc(&self.wan)),
            (self.ifb.clone(), tc(&self.ifb)),
            (
                "ethtool".to_owned(),
                Cmd::new(ETHTOOL).args(["-S", self.wan.as_str()]),
            ),
        ];
        match self.bounded(job, 3000).await {
            None => out.push((
                "warn",
                "tc and ethtool didn't answer: the kernel's network lock (rtnl) may be stuck"
                    .to_owned(),
            )),
            Some(found) => {
                for dev in [self.wan.clone(), self.ifb.clone()] {
                    let mut idle = 0_usize;
                    for q in qdiscs(found.get(&dev).map(|o| o.stdout.as_slice())) {
                        match tc_line(&dev, &q) {
                            Some(t) => out.push(("info", t)),
                            None => idle = idle.saturating_add(1),
                        }
                    }
                    if idle > 0 {
                        out.push(("info", format!("tc {dev}: {idle} more CAKE queues, empty")));
                    }
                }
                let e = found
                    .get("ethtool")
                    .map_or(&[][..], |o| o.stdout.as_slice());
                out.push((
                    "info",
                    format!("ethtool -S {}: {}", self.wan, ethtool_nonzero(e)),
                ));
            }
        }
        let bql = self.bql_text();
        let timeouts = nan_text(self.tx_timeouts());
        out.push((
            "info",
            format!(
                "bql {}: {}; tx timeouts {timeouts}",
                self.wan,
                if bql.is_empty() {
                    "nothing in flight"
                } else {
                    &bql
                }
            ),
        ));
    }

    /// Wi-Fi: the driver's queues, from the driver's memory (no chip
    /// registers, no firmware commands), and the last sample's devices.
    fn snapshot_wifi(&self, out: &mut Vec<(&'static str, String)>) {
        let phys: Vec<String> = self
            .env
            .root
            .list(DEBUGFS)
            .into_iter()
            .filter(|p| p.starts_with("phy"))
            .collect();
        for phy in phys {
            let dir = format!("{DEBUGFS}/{phy}");
            let xq = self.bytes_of(&format!("{dir}/mt76/xmit-queues"));
            if !xq.is_empty() {
                out.push((
                    "info",
                    format!(
                        "{phy} xmit-queues, queued (head/tail): {}",
                        xmit_queues(&xq)
                    ),
                ));
            }
            let aql = self.bytes_of(&format!("{dir}/aql_pending"));
            if !aql.is_empty() {
                out.push((
                    "info",
                    format!("{phy} aql_pending (us): {}", aql_parts(&aql)),
                ));
            }
        }
        if self.stations.is_empty() {
            out.push(("info", "devices: none".to_owned()));
        }
        for st in &self.stations {
            let (level, text) = self.station_line(st);
            out.push((level, format!("device {text}")));
        }
    }

    /// The way out: the ceilings, the WAN, the gateway, the kernel's last
    /// lines.
    async fn snapshot_way_out(&self, conn: bool, out: &mut Vec<(&'static str, String)>) {
        let (level, res) = self.resources();
        out.push((level, format!("res: {res}")));
        let wan = self.wan_status(conn, None).await;
        let gw = gateway_text(
            &self.bytes_of("/proc/net/route"),
            &self.bytes_of("/proc/net/arp"),
        );
        out.push(("info", format!("wan: {}; {gw}", wan_text(&wan))));
        let dmesg = self
            .env
            .run(Cmd::new(DMESG).max_stdout(64 << 20))
            .await
            .map_or_else(Vec::new, |o| o.stdout);
        for l in lines_of(read::tail(&dmesg, 20)).filter(|l| !l.is_empty()) {
            out.push(("info", format!("dmesg: {}", String::from_utf8_lossy(l))));
        }
    }

    fn flush_snapshot(&mut self, when: &str, out: &mut Vec<(&'static str, String)>) {
        if let Some(d) = self.debug_log.as_mut() {
            for (level, text) in out.iter() {
                d.file.write(&[
                    when.as_bytes(),
                    b" daemon.",
                    level.as_bytes(),
                    b" snapshot: ",
                    text.as_bytes(),
                ]);
            }
        }
        out.clear();
    }
}

/// Logical WAN interface names polled for debug-log status and transitions.
/// Always begins with `wan` and `wan6` (matching single-WAN output), followed
/// by any enabled `mwan3` interfaces and `mfwan_lan*` interfaces.
fn tracked_wan_interfaces(root: &Root) -> Vec<String> {
    let mut out = vec!["wan".to_owned(), "wan6".to_owned()];
    let mut push = |name: &str| {
        if !name.is_empty() && !out.iter().any(|existing| existing == name) {
            out.push(name.to_owned());
        }
    };
    let uci = Uci::new(root.clone());
    if let Ok(Some(mwan3)) = uci.load("mwan3")
        && mwan3.get_str("globals", "enabled") != Some("0")
    {
        for (_, sec) in mwan3.of_type("interface") {
            if sec.get_str("enabled") == Some("1") {
                push(&sec.name);
            }
        }
    }
    if let Ok(Some(network)) = uci.load("network") {
        for (_, sec) in network.of_type("interface") {
            if sec.name.starts_with("mfwan_lan") && sec.get_str("disabled") != Some("1") {
                push(&sec.name);
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn tracked_wan_interfaces_includes_mwan3_and_mfwan_ports() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Root::at(tmp.path());
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();

        // Single-WAN default (no mwan3)
        assert_eq!(tracked_wan_interfaces(&root), vec!["wan", "wan6"]);

        // Dual-WAN with mwan3 enabled and mfwan_lan1 / mfwan_lan3
        std::fs::write(
            root.path("/etc/config/mwan3"),
            "config globals 'globals'\n\toption enabled '1'\n\
             config interface 'mfwan_lan1'\n\toption enabled '1'\n\
             config interface 'wan'\n\toption enabled '1'\n\
             config interface 'wan2'\n\toption enabled '1'\n",
        )
        .unwrap();
        std::fs::write(
            root.path("/etc/config/network"),
            "config interface 'wan'\n\toption device 'eth1'\n\
             config interface 'mfwan_lan1'\n\toption device 'lan1.35'\n\
             config interface 'mfwan_lan3'\n\toption device 'lan3.35'\n\
             config interface 'mfwan_lan4'\n\toption device 'lan4'\n\toption disabled '1'\n",
        )
        .unwrap();
        assert_eq!(
            tracked_wan_interfaces(&root),
            vec!["wan", "wan6", "mfwan_lan1", "wan2", "mfwan_lan3"]
        );

        // mwan3 disabled still tracks enabled mfwan_lan* interfaces, omits mwan3-only wan2
        std::fs::write(
            root.path("/etc/config/mwan3"),
            "config globals 'globals'\n\toption enabled '0'\n\
             config interface 'wan2'\n\toption enabled '1'\n",
        )
        .unwrap();
        assert_eq!(
            tracked_wan_interfaces(&root),
            vec!["wan", "wan6", "mfwan_lan1", "mfwan_lan3"]
        );
    }
}
