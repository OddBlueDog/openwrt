//! `status`, `config`, `set`, `enable`, `action`: banIP's state for the
//! page and the Dashboard, its settings, its runs.

use std::sync::Arc;

use milkflint_sys::uci::Batch;
use milkflint_sys::{Cmd, Runner};
use milkflint_ubus::Call;
use serde_json::{Map, Value, json};

use super::{Banip, Conf, MANAGED, fail, ok};
use crate::banip::model::options::{self, Ctx};
use crate::banip::model::status::{self, Estimate, Selection};
use crate::banip::model::{feeds, lists, schedule, uc};
use crate::banip::wire;

const LICENSES: &str = "/www/licenses";

impl<R: Runner + 'static> Banip<R> {
    /// banIP's own catalogue (`banip.feeds`), an object.
    pub fn builtin_feeds(&self) -> Map<String, Value> {
        match self.read_json(super::FEEDS) {
            Some(Value::Object(o)) => o,
            _ => Map::new(),
        }
    }

    /// The page's own feeds file.
    pub fn own_feeds(&self) -> Map<String, Value> {
        feeds::own_feeds(self.read_json(super::OWN_FEEDS))
    }

    /// `catalogue()`.
    pub fn catalogue(&self) -> Value {
        let text = self.root.read_lossy(super::CUSTOM).unwrap_or_default();
        feeds::catalogue(&self.builtin_feeds(), &self.own_feeds(), &text)
    }

    /// `countries()`.
    pub fn countries(&self) -> Vec<Value> {
        status::countries(&self.root.read_lossy(super::COUNTRIES).unwrap_or_default())
    }

    /// `ctx_for()`: the catalogue's names and the countries' regions.
    pub fn ctx(&self) -> Ctx {
        let mut ctx = Ctx::default();
        for f in self
            .catalogue()
            .get("feeds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let _: bool = ctx.feeds.insert(uc::template(f.get("name")));
        }
        for c in self.countries() {
            drop(
                ctx.countries
                    .insert(uc::template(c.get("code")), uc::field(Some(&c), "region")),
            );
        }
        ctx
    }

    /// The report's file (`ban_reportdir/ban_report.jsn`).
    pub fn report_file(conf: &Conf) -> String {
        let dir = conf
            .text("banip", "global", "ban_reportdir")
            .unwrap_or_else(|| "/tmp/banIP-report".to_owned());
        format!("{dir}/ban_report.jsn")
    }

    /// `read_report(c)`: banIP's last report, when it has sets.
    pub fn read_report(&self, conf: &Conf) -> Option<Value> {
        self.read_json(&Self::report_file(conf))
            .filter(|r| r.is_object() && r.get("sets").is_some_and(Value::is_object))
    }

    /// `known_counts(c)`: entries per set from banIP's last report.
    pub fn known_counts(&self, conf: &Conf) -> Map<String, Value> {
        let mut out = Map::new();
        let report = self.read_report(conf);
        for (k, v) in report
            .as_ref()
            .and_then(|r| r.get("sets"))
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let n = uc::num(uc::plus(uc::get(Some(v), "cnt_elements")));
            drop(out.insert(k.clone(), n));
        }
        out
    }

    /// `runtime_info()`.
    pub fn runtime_info(&self) -> Value {
        status::runtime_info(self.runtime().as_ref())
    }

    fn cpus(&self) -> i64 {
        status::cpus(&self.root.read_or_empty("/proc/cpuinfo"))
    }

    /// `estimate(selection, known)`.
    fn estimate(&self, sel: &Selection, known: &Map<String, Value>) -> Estimate {
        status::estimate(&self.meta(), self.cpus(), sel, known)
    }

    /// A run's progress: the lists it has done of those it has to do.
    async fn progress(&self, conf: &Conf, run: &Value) -> (i64, i64) {
        let o = options::current(&self.spec(), conf.pkg("banip"));
        let fams = [("ban_protov4", "url_4"), ("ban_protov6", "url_6")]
            .into_iter()
            .filter(|(option, _)| o.get(*option).and_then(Value::as_str) == Some("1"))
            .map(|(_, url)| url);
        let cat = self.catalogue();
        let entries: Vec<&Value> = cat
            .get("feeds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .collect();
        let mut expected: i64 = 0;
        for f in o
            .get("ban_feed")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            // the last of a name in the catalogue
            let Some(x) = entries.iter().rev().find(|e| e.get("name") == Some(f)) else {
                continue;
            };
            let addresses = fams.clone().filter(|url| uc::truthy(x.get(*url)));
            expected = expected.saturating_add_unsigned(addresses.map(|_| 1).sum());
        }
        let mut done: i64 = 0;
        if run.get("action").and_then(Value::as_str) == Some("reload") {
            if let Value::String(dir) = Self::backup_dir(conf) {
                let started = uc::plus(run.get("started")).as_f64();
                for n in self.root.list(&dir) {
                    let mtime = self.mtime(&format!("{dir}/{n}")).unwrap_or(0);
                    #[allow(clippy::cast_precision_loss, reason = "seconds since 1970")]
                    let recent = mtime as f64 >= started;
                    if backup_name(&n)
                        && !n.starts_with("banIP.allowlist.")
                        && !n.starts_with("banIP.blocklist.")
                        && recent
                    {
                        done = done.saturating_add(1);
                    }
                }
            }
        } else {
            for (s, _) in self.sets().await {
                let local = s.starts_with("allowlist.") || s.starts_with("blocklist.");
                if !local && s != "syn_flood_v4" && s != "syn_flood_v6" {
                    done = done.saturating_add(1);
                }
            }
        }
        (done.min(expected), expected)
    }

    /// `schedule(c)`.
    fn schedule(&self, conf: &Conf) -> Value {
        let s = conf
            .text("milkflint", "banip", "schedule")
            .unwrap_or_else(|| "daily".into());
        let t = conf
            .text("milkflint", "banip", "time")
            .unwrap_or_else(|| "04:00".into());
        let d = conf
            .text("milkflint", "banip", "day")
            .unwrap_or_else(|| "0".into());
        let next = schedule::next_update(&self.tz(), Some(&s), Some(&t), Some(&d), self.now());
        json!({
            "schedule": s,
            "time": t,
            "day": uc::num(milkflint_core::uc::to_number(&d)),
            "next": next,
        })
    }

    /// `as_codes(c)`: the countries blocked (the chosen and their regions').
    fn as_codes(&self, conf: &Conf) -> Vec<String> {
        if !conf
            .list("banip", "global", "ban_feed")
            .iter()
            .any(|f| f == "country")
        {
            return Vec::new();
        }
        let mut out = conf.list("banip", "global", "ban_country");
        let regions = conf.list("banip", "global", "ban_region");
        if !regions.is_empty() {
            for x in self.countries() {
                let code = uc::template(x.get("code"));
                let region = uc::template(x.get("region"));
                if regions.contains(&region) && !out.contains(&code) {
                    out.push(code);
                }
            }
        }
        out
    }
}

/// `^banIP\.[a-z0-9]+(\.[a-z0-9]+)?\.v[46]\.gz$`: a list's backup.
fn backup_name(n: &str) -> bool {
    let Some(rest) = n.strip_prefix("banIP.").and_then(|r| r.strip_suffix(".gz")) else {
        return false;
    };
    let parts: Vec<&str> = rest.split('.').collect();
    let word = |p: &&str| {
        !p.is_empty()
            && p.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    };
    match parts.as_slice() {
        [a, v] | [a, _, v] if matches!(*v, "v4" | "v6") => {
            word(a) && parts.iter().rev().skip(1).all(word)
        }
        _ => false,
    }
}

/// The page's state of banIP, and why when it's `error`.
fn state_of(
    enabled: bool,
    mode: &str,
    rt_status: Option<&str>,
    st: &Value,
    loaded: bool,
    running: bool,
) -> (&'static str, Value) {
    let last_ok_false = uc::get(uc::get(Some(st), "last"), "ok") == Some(&json!(false));
    let state = if !enabled {
        "off"
    } else if mode == "ap" {
        "ap"
    } else if rt_status == Some("processing") || uc::truthy(uc::get(Some(st), "run")) {
        "updating"
    } else if rt_status == Some("error") || last_ok_false {
        "error"
    } else if loaded {
        "protecting"
    } else if rt_status == Some("active") {
        "error"
    } else if running {
        "updating"
    } else {
        "stopped"
    };
    let reason = if state == "error" {
        let last_error = uc::get(uc::get(Some(st), "last"), "error").filter(|v| !v.is_null());
        let err_message = uc::get(uc::get(Some(st), "error"), "message").filter(|v| !v.is_null());
        match (last_error, err_message) {
            (Some(e), _) | (None, Some(e)) => e.clone(),
            (None, None) if rt_status == Some("active") && !loaded => json!("table_missing"),
            _ => Value::Null,
        }
    } else {
        Value::Null
    };
    (state, reason)
}

/// `status`'s `drops`: the monitor's series, and the last hour's and day's.
fn drops_of(series: &Value, counting: bool) -> Value {
    let series_of = |k: &str| uc::get(Some(series), k).filter(|v| !v.is_null()).cloned();
    let pick = if counting { "counted" } else { "logged" };
    json!({
        "step": series_of("step").unwrap_or_else(|| json!(300)),
        "end": series_of("end").unwrap_or(Value::Null),
        "counted": series_of("counted").unwrap_or_else(|| json!([])),
        "logged": series_of("logged").unwrap_or_else(|| json!([])),
        "flood": series_of("flood").unwrap_or_else(|| json!([])),
        "hour": status::sum(series_of(pick).as_ref(), 12),
        "day": status::sum(series_of(pick).as_ref(), 288),
        "source": if counting { "counters" } else { "log" },
    })
}

pub(super) async fn status<R: Runner + 'static>(s: Arc<Banip<R>>, call: Call, (): ()) -> Value {
    if !s.installed() {
        return json!({ "installed": false });
    }
    let bus = call.bus();
    let conf = Conf::load(&s.root, &["banip", "milkflint"]);
    let enabled = conf.text("banip", "global", "ban_enabled").as_deref() == Some("1");
    let mode = conf.mode();
    let rt = s.runtime_info();
    let st = s.read_json(super::STATE).unwrap_or_else(|| json!({}));
    let loaded = s.table_loaded().await;
    let running = Banip::<R>::service_running(bus).await;
    let (version, source) = s.package_info();
    let rt_status = uc::get(Some(&rt), "status").and_then(Value::as_str);
    let st_run = uc::get(Some(&st), "run");
    let (state, reason) = state_of(enabled, mode, rt_status, &st, loaded, running);
    let series = uc::get(Some(&st), "series")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let counting = conf.text("banip", "global", "ban_nftcount").as_deref() == Some("1");
    let run = match st_run.filter(|r| uc::truthy(*r)) {
        Some(r) => {
            let (done, expected) = s.progress(&conf, r).await;
            let mut m = r.as_object().cloned().unwrap_or_default();
            drop(m.insert("done".into(), json!(done)));
            drop(m.insert("expected".into(), json!(expected)));
            Value::Object(m)
        }
        None => Value::Null,
    };
    let feeds = uc::uniq(
        uc::get(Some(&rt), "sets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|x| {
                uc::template(Some(x))
                    .split('.')
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            })
            .filter(|f| f != "allowlist" && f != "blocklist"),
    );
    let lic = |name: &str| {
        let path = format!("{LICENSES}/{name}/COPYING");
        if s.root.exists(&path) {
            json!(format!("/licenses/{name}/COPYING"))
        } else {
            Value::Null
        }
    };
    json!({
        "installed": true,
        "version": version,
        "source": source,
        "licenses": { "banip": lic("banip"), "gawk": lic("gawk") },
        "enabled": enabled,
        "mode": mode,
        "state": state,
        "reason": reason,
        "table": loaded,
        "service": running,
        "monitor": Banip::<R>::monitor_running(bus).await,
        "elements": uc::get(uc::get(Some(&rt), "counts"), "elements").filter(|v| !v.is_null()).cloned().unwrap_or(Value::Null),
        "feeds": feeds,
        "countries": s.as_codes(&conf),
        "run": run,
        "last": uc::get(Some(&st), "last").cloned().unwrap_or(Value::Null),
        "last_run": uc::get(Some(&rt), "last").cloned().unwrap_or(Value::Null),
        "schedule": s.schedule(&conf),
        "counting": counting,
        "logging": {
            "inbound": conf.text("banip", "global", "ban_loginbound").as_deref() == Some("1"),
            "outbound": conf.text("banip", "global", "ban_logoutbound").as_deref() == Some("1"),
        },
        "drops": drops_of(&series, counting),
        "autoblocked": uc::get(uc::get(Some(&st), "events"), "autoblocked").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!(0)),
        "memory": status::memory_json(&s.root.read_or_empty("/proc/meminfo")),
        "now": s.now(),
    })
}

pub(super) async fn config<R: Runner + 'static>(s: Arc<Banip<R>>, call: Call, (): ()) -> Value {
    if !s.installed() {
        return json!({ "installed": false });
    }
    let conf = Conf::load(
        &s.root,
        &["banip", "milkflint", "wireless", "network", "firewall"],
    );
    let cat = s.catalogue();
    let own = s.own_feeds();
    let mem = status::memory_json(&s.root.read_or_empty("/proc/meminfo"));
    let spec = s.spec();
    let mut mf = Map::new();
    for (k, o) in spec.milkflint() {
        let v = match conf.get("milkflint", "banip", &k) {
            Value::Null => uc::field(Some(&o), "default"),
            v => v,
        };
        drop(mf.insert(k, v));
    }
    let mut radios = Vec::new();
    for (_, w) in conf
        .pkg("wireless")
        .into_iter()
        .flat_map(|p| p.of_type("wifi-device"))
    {
        let c = uc::uci_value(w.get("country"));
        if uc::truthy(Some(&c)) {
            radios.push(json!(uc::template(Some(&c)).to_ascii_lowercase()));
        }
    }
    let dump = crate::redirect::interfaces(call.bus())
        .await
        .unwrap_or_default();
    let x = |p: &str| s.root.is_executable(p);
    json!({
        "installed": true,
        "options": options::current(&spec, conf.pkg("banip")),
        "milkflint": mf,
        "managed": {
            "ports": conf.list("milkflint", "banip", "managed_ports"),
            "udp": conf.text("milkflint", "banip", "managed_udp").as_deref() == Some("1"),
            "wireguard": Banip::<R>::wireguard_ports(conf.pkg("network")),
        },
        "catalogue": cat.get("feeds").cloned().unwrap_or_else(|| json!([])),
        "custom": {
            "state": cat.get("state").cloned().unwrap_or(Value::Null),
            "loads": cat.get("custom_loads").cloned().unwrap_or(Value::Null),
            "own": feeds::own_list(&own).keys().cloned().collect::<Vec<_>>(),
        },
        "countries": s.countries(),
        "meta": (*s.meta()).clone(),
        "known": s.known_counts(&conf),
        "memory": mem,
        "cpus": s.cpus(),
        "runtime": s.runtime_info(),
        "wifi_country": radios.into_iter().next().unwrap_or(Value::Null),
        "inside": Banip::<R>::inside_networks(conf.pkg("firewall"), &dump),
        "tools": {
            "msmtp": x("/usr/bin/msmtp"),
            "conntrack": x("/usr/sbin/conntrack"),
            "curl": x("/usr/bin/curl"),
            "wget": x("/usr/libexec/wget-ssl") || x("/usr/bin/wget-ssl"),
        },
        "install": s.read_json(super::INSTALL).unwrap_or(Value::Null),
        "cgi": x("/www/cgi-bin/banip"),
        "mode": conf.mode(),
        "enabled": conf.text("banip", "global", "ban_enabled").as_deref() == Some("1"),
    })
}

/// The country codes a selection blocks: the chosen and their regions'.
fn expand(o: &Map<String, Value>, ctx: &Ctx) -> Vec<String> {
    let mut out: Vec<String> = o
        .get("ban_country")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|v| uc::template(Some(v)))
        .collect();
    let regions: Vec<String> = o
        .get("ban_region")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|v| uc::template(Some(v)))
        .collect();
    for (code, region) in &ctx.countries {
        if regions.contains(&uc::template(Some(region))) && !out.contains(code) {
            out.push(code.clone());
        }
    }
    out
}

/// `selection(o, ctx)`.
fn selection(o: &Map<String, Value>, ctx: &Ctx) -> Selection {
    let s = |k: &str| o.get(k).and_then(Value::as_str);
    let cores = o
        .get("ban_cores")
        .filter(|v| uc::truthy(*v))
        .map(|v| uc::plus(Some(v)));
    Selection {
        feeds: o
            .get("ban_feed")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|v| uc::template(Some(v)))
            .collect(),
        countries: expand(o, ctx),
        asns: o
            .get("ban_asn")
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
        counters: s("ban_nftcount") == Some("1"),
        split: uc::plus(o.get("ban_splitsize")),
        cores,
        v4: s("ban_protov4") != Some("0") || s("ban_autodetect") != Some("0"),
        v6: s("ban_protov6") != Some("0") || s("ban_autodetect") != Some("0"),
    }
}

/// The allowlist's own entries: not MilkFlint's, not banIP's uplink lines.
fn own_allowed(text: &str) -> usize {
    lists::parse_list(text)
        .iter()
        .filter(|e| {
            let c = e.comment.as_deref().unwrap_or_default();
            e.kind.is_address() && !c.starts_with(MANAGED) && !c.starts_with("uplink added on ")
        })
        .count()
}

/// The options that size what banIP loads.
const SIZING: [&str; 9] = [
    "ban_feed",
    "ban_country",
    "ban_region",
    "ban_asn",
    "ban_nftcount",
    "ban_splitsize",
    "ban_cores",
    "ban_protov4",
    "ban_protov6",
];

/// `set`'s checks of each value: what's wrong (`Err`: a rule's pattern
/// musl refuses, which threw in the plugin).
fn problems_of(
    spec: &options::Spec,
    ctx: &Ctx,
    wanted: &Map<String, Value>,
    ours: &Map<String, Value>,
) -> Result<Vec<Value>, ()> {
    let mut problems = Vec::new();
    for (name, v) in wanted {
        let settable = spec
            .option(name)
            .filter(|o| uc::truthy(*o))
            .is_some_and(|o| o.get("apply").and_then(Value::as_str) != Some("own"));
        if !settable {
            problems.push(json!({ "field": name, "reason": "not_settable" }));
            continue;
        }
        if v.is_null() {
            continue;
        }
        if let Some(why) = options::check_value(spec, name, v, Some(ctx)).map_err(drop)? {
            problems.push(json!({ "field": name, "reason": why }));
        }
    }
    for (name, v) in ours {
        if let Some(why) = options::check_milkflint(spec, name, v).map_err(drop)? {
            problems.push(json!({ "field": format!("milkflint.{name}"), "reason": why }));
        }
    }
    Ok(problems)
}

/// banIP's options and MilkFlint's own written (`uci batch`, committed):
/// whether any of MilkFlint's changed; `None` when they can't be saved.
async fn save<R: Runner + 'static>(
    s: &Banip<R>,
    conf: &Conf,
    after: &Map<String, Value>,
    changed: &[String],
    ours: &Map<String, Value>,
) -> Option<bool> {
    let mut batch = Batch::new();
    for name in changed {
        let present = conf
            .pkg("banip")
            .and_then(|p| p.get("global", name))
            .is_some();
        // none of them: the option goes
        let none = |v: &Value| v.is_null() || v.as_array().is_some_and(Vec::is_empty);
        match after.get(name).filter(|v| !none(v)) {
            None => {
                let _: &mut Batch = batch.delete("banip", "global", Some(name), present);
            }
            Some(Value::Array(items)) => {
                let values: Vec<String> = items.iter().map(|v| uc::template(Some(v))).collect();
                let _: &mut Batch =
                    batch.set_list_as_ucode("banip", "global", name, &values, present);
            }
            Some(v) => {
                let _: &mut Batch = batch.set("banip", "global", name, &uc::template(Some(v)));
            }
        }
    }
    let mut ours_changed = false;
    let mut has_section = conf.has_section("milkflint", "banip");
    for (name, v) in ours {
        if !has_section {
            let _: &mut Batch = batch.section("milkflint", "banip", "banip");
            has_section = true;
        }
        if conf.get("milkflint", "banip", name) != *v {
            let _: &mut Batch = batch.set("milkflint", "banip", name, &uc::template(Some(v)));
            ours_changed = true;
        }
    }
    s.saved(&batch).await.then_some(ours_changed)
}

/// What the lists `after` would take while banIP loads them, against
/// what's free: `Err` with the refusal when the router can't.
fn memory_of<R: Runner + 'static>(
    s: &Banip<R>,
    conf: &Conf,
    ctx: &Ctx,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
) -> Result<Value, Value> {
    let known = s.known_counts(conf);
    let est = s.estimate(&selection(after, ctx), &known);
    let rt = s.runtime_info();
    let now_est = s.estimate(&selection(before, ctx), &known);
    let now_entries = uc::plus(uc::get(uc::get(Some(&rt), "counts"), "elements"))
        .as_i64()
        .unwrap_or(0);
    let mut m = status::memory_check(
        &s.root.read_or_empty("/proc/meminfo"),
        &est,
        now_entries,
        now_est.per_entry,
    );
    if m.get("ok") == Some(&json!(true)) {
        return Ok(Value::Object(m));
    }
    drop(m.insert("kept_kb".into(), json!(est.kept_kb)));
    drop(m.insert("load_kb".into(), json!(est.load_kb)));
    drop(m.insert("entries".into(), json!(est.entries)));
    Err(fail("memory", json!({ "memory": m })))
}

pub(super) async fn set<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::SetArgs,
) -> Value {
    if !s.installed() {
        return fail("not_installed", json!({}));
    }
    let wanted = a.options.unwrap_or_default();
    let ours = a.milkflint.unwrap_or_default();
    if wanted.len() > 200 || ours.len() > 10 {
        return fail("args", json!({}));
    }
    let conf = Conf::load(&s.root, &["banip", "milkflint"]);
    let ctx = s.ctx();
    let spec = s.spec();
    let Ok(problems) = problems_of(&spec, &ctx, &wanted, &ours) else {
        return internal("a rule's pattern");
    };
    if !problems.is_empty() {
        return fail("invalid", json!({ "problems": problems }));
    }
    let before = options::current(&spec, conf.pkg("banip"));
    let mut after = before.clone();
    for (name, v) in &wanted {
        let kind = uc::get(spec.option(name), "type").and_then(Value::as_str);
        let value = match v {
            Value::Null if kind == Some("list") => json!([]),
            // banIP 2 resets zero-padded firewall numbers to its defaults.
            Value::String(text) if kind == Some("int") => {
                json!(uc::template(Some(&uc::num(milkflint_core::uc::to_number(
                    text
                )))))
            }
            other => other.clone(),
        };
        drop(after.insert(name.clone(), value));
    }
    let changed: Vec<String> = wanted
        .keys()
        .filter(|k| before.get(*k).unwrap_or(&Value::Null) != after.get(*k).unwrap_or(&Value::Null))
        .cloned()
        .collect();
    let on = |m: &Map<String, Value>, k: &str| m.get(k).and_then(Value::as_str) == Some("1");
    // allowlist-only mode blocks everything the allowlist doesn't hold
    let urls = after
        .get("ban_allowurl")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if on(&after, "ban_allowlistonly")
        && !on(&before, "ban_allowlistonly")
        && own_allowed(&s.root.read_lossy(super::ALLOWLIST).unwrap_or_default()) == 0
        && urls == 0
    {
        return fail("allowlist_empty", json!({}));
    }
    // the memory the lists need, while banIP loads them, against what's free
    let mem = if changed.iter().any(|k| SIZING.contains(&k.as_str())) {
        match memory_of(&s, &conf, &ctx, &before, &after) {
            Ok(m) => m,
            Err(refused) => return refused,
        }
    } else {
        Value::Null
    };
    let Some(ours_changed) = save(&s, &conf, &after, &changed, &ours).await else {
        return fail("write", json!({}));
    };
    // MilkFlint's part (the schedule's crontab, the always-allowed ports):
    // a commit from here doesn't tell procd, so its init is asked itself
    if !changed.is_empty() || ours_changed {
        s.start(Cmd::new("/etc/init.d/milkflint-banip").arg("reload"));
    }
    let restart: Vec<&String> = changed
        .iter()
        .filter(|k| {
            spec.option(k)
                .and_then(|o| o.get("apply"))
                .and_then(Value::as_str)
                == Some("restart")
        })
        .collect();
    let conf_now = Conf::load(&s.root, &["banip", "milkflint"]);
    let action = if !restart.is_empty() && on(&after, "ban_enabled") && conf_now.mode() != "ap" {
        let groups = uc::uniq(
            restart
                .iter()
                .filter_map(|k| {
                    spec.option(k)
                        .and_then(|o| o.get("refetch"))
                        .filter(|g| !g.is_null())
                })
                .map(|g| uc::template(Some(g))),
        );
        s.drop_backups(&conf_now, &groups);
        s.background("restart");
        json!("restart")
    } else {
        Value::Null
    };
    ok(json!({ "action": action, "changed": changed, "memory": mem }))
}

/// What a thrown error answered: `{ error: 'internal' }` (and the log).
pub(super) fn internal(what: &str) -> Value {
    tracing::warn!("milkflint.banip: {what}");
    fail("internal", json!({}))
}

pub(super) async fn enable<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::EnableArgs,
) -> Value {
    if !s.installed() {
        return fail("not_installed", json!({}));
    }
    let conf = Conf::load(&s.root, &["milkflint"]);
    let on = a.on == Some(true);
    if on && conf.mode() == "ap" {
        return fail("access_point", json!({}));
    }
    let mut batch = Batch::new();
    let _: &mut Batch = batch.set("banip", "global", "ban_enabled", if on { "1" } else { "0" });
    if !s.saved(&batch).await {
        return fail("write", json!({}));
    }
    let ours = "/etc/init.d/milkflint-banip";
    let delete = ["delete", "table", "inet", "banIP"];
    if on {
        // MilkFlint's init: banIP's start at boot, the schedule, the
        // monitor, and banIP itself (once)
        s.in_turn(&[&[ours, "enable"], &[ours, "restart"]]);
    } else {
        // its rules go at once; its service and the rest right after
        let _: bool = s.succeeds(Cmd::new(super::NFT).args(delete)).await;
        s.in_turn(&[
            &[super::INIT, "stop"],
            &[super::NFT, "delete", "table", "inet", "banIP"],
            &[super::INIT, "disable"],
            &[ours, "reload"],
        ]);
    }
    ok(json!({}))
}

pub(super) async fn action<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::ActionArgs,
) -> Value {
    let name = a.name.unwrap_or_default();
    if !matches!(name.as_str(), "reload" | "restart" | "report") {
        return fail("action", json!({}));
    }
    let conf = Conf::load(&s.root, &["banip", "milkflint"]);
    if name != "report" && conf.text("banip", "global", "ban_enabled").as_deref() != Some("1") {
        return fail("off", json!({}));
    }
    if name != "report" && conf.mode() == "ap" {
        return fail("access_point", json!({}));
    }
    if name == "report" && !s.table_loaded().await {
        return fail("off", json!({}));
    }
    s.background(&name);
    ok(json!({}))
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use milkflint_sys::{FakeRunner, Output};
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{Bus, HandlerError, Object, Policy};

    use super::super::tests::{NOW, call, exe, put, read, router, seen, served};
    use super::*;
    use crate::tests::netifd;

    const TABLE: &str = "/usr/sbin/nft -t list chain inet banIP _reject";
    const SETS: &str = "/usr/sbin/nft -tj list sets table inet banIP";

    /// procd, with banIP's rule loader and the monitor running.
    fn procd() -> Object {
        const NAME: &Policy = &[("name", milkflint_ubus::ArgType::String)];
        Object::new("service").method("list", NAME, |_: Call, a: Map<String, Value>| async move {
            let instances = if a["name"] == "banip" {
                json!({ "banip-monitor": { "running": false }, "banip": { "running": true } })
            } else {
                json!({ "monitor": { "running": true } })
            };
            Ok::<Value, HandlerError>(
                json!({ uc::template(a.get("name")): { "instances": instances } }),
            )
        })
    }

    async fn with_system(fake: &FakeUbusd) -> Bus {
        let bus = Bus::start_at(fake.path(), vec![procd(), netifd()]);
        bus.connected(std::time::Duration::from_secs(5))
            .await
            .unwrap();
        bus
    }

    /// banIP on, with a feed, a country and a region chosen, and its last
    /// run's files there.
    fn blocking() -> tempfile::TempDir {
        let dir = router();
        let d = dir.path();
        put(
            d,
            "/etc/config/banip",
            "config banip 'global'\n\toption ban_enabled '1'\n\toption ban_protov4 '1'\n\
             \toption ban_protov6 '1'\n\tlist ban_feed 'debl'\n\tlist ban_feed 'country'\n\
             \tlist ban_feed 'gone'\n\tlist ban_country 'de'\n\tlist ban_region 'RIPE'\n\
             \toption ban_nftcount '1'\n\toption ban_loginbound '1'\n",
        );
        put(
            d,
            super::super::FEEDS,
            r#"{ "debl": { "url_4": "https://a.example/4", "url_6": "https://a.example/6", "rule": "feed 1", "descr": "debl" },
                 "country": { "url_4": "https://a.example/c", "rule": "feed 1", "descr": "country" } }"#,
        );
        put(
            d,
            super::super::RUNTIME,
            r#"{ "status": "active", "active_feeds": ["allowlist.v4", "debl.v4", "country.v4", "-"],
                 "element_count": "150 (chains: 7, sets: 15, rules: 59)",
                 "last_run": "mode: restart, date / time: 2026-11-29 18:50:00, duration: 1m 5s, memory: 100 MB" }"#,
        );
        put(
            d,
            "/tmp/banIP-report/ban_report.jsn",
            r#"{ "sets": { "debl.v4": { "cnt_elements": "12" }, "debl.v6": {} } }"#,
        );
        dir
    }

    /// A run under way: how far it is, by the sets it has loaded or, as it
    /// reloads, by the lists it has downloaded.
    #[tokio::test]
    async fn the_state_while_blocking_and_during_a_run() {
        let dir = blocking();
        let d = dir.path();
        put(
            d,
            super::super::STATE,
            r#"{ "last": { "ok": true }, "series": { "step": 300, "end": 9, "counted": [5, 1, 2], "logged": [1] },
                 "events": { "autoblocked": 3 } }"#,
        );
        put(d, "/www/licenses/banip/COPYING", "GPL");
        put(
            d,
            super::super::APK_DB,
            "P:banip\nV:1.9.2-r4\nU:https://github.com/openwrt/packages/tree/0123abc/net/banip\n\n",
        );
        let sets: Value = ["allowlist.v4", "syn_flood_v4", "debl.v4", "country.v4"]
            .iter()
            .map(|n| json!({ "set": { "name": n, "table": "banIP" } }))
            .collect();
        let runner = FakeRunner::new()
            .answer(TABLE, Output::ok(""))
            .answer(SETS, Output::ok(json!({ "nftables": sets }).to_string()));
        let (fake, _s, client) = served(d, runner).await;
        let _system = with_system(&fake).await;

        let st = call(&client, "status", json!({})).await;
        for (key, value) in [
            ("state", json!("protecting")),
            ("reason", Value::Null),
            ("table", json!(true)),
            ("service", json!(true)),
            ("monitor", json!(true)),
            ("version", json!("1.9.2-r4")),
            (
                "source",
                json!("https://github.com/openwrt/packages/tree/0123abc/net/banip"),
            ),
            (
                "licenses",
                json!({ "banip": "/licenses/banip/COPYING", "gawk": null }),
            ),
            ("elements", json!(150)),
            ("feeds", json!(["debl", "country"])),
            // the region's too, once each
            ("countries", json!(["de", "fr"])),
            ("run", Value::Null),
            (
                "last_run",
                json!({ "mode": "restart", "at": "2026-11-29 18:50:00", "duration": 65, "memory": "100 MB" }),
            ),
            ("counting", json!(true)),
            ("logging", json!({ "inbound": true, "outbound": false })),
            (
                "drops",
                json!({ "step": 300, "end": 9, "counted": [5, 1, 2], "logged": [1], "flood": [],
                        "hour": 8, "day": 8, "source": "counters" }),
            ),
            ("autoblocked", json!(3)),
        ] {
            assert_eq!(st[key], value, "{key}");
        }

        // the allowlist's and the flood sets are no lists to wait for, nor is
        // a feed the catalogue no longer has
        put(
            d,
            super::super::STATE,
            &json!({ "run": { "action": "restart", "started": NOW } }).to_string(),
        );
        let st = call(&client, "status", json!({})).await;
        assert_eq!(st["state"], "updating");
        assert_eq!(
            st["run"],
            json!({ "action": "restart", "started": NOW, "done": 2, "expected": 3 })
        );

        // a reload: what it has downloaded since it started
        for n in [
            "banIP.debl.v4.gz",
            "banIP.allowlist.v4.gz",
            "banIP.x_y.gz",
            "other",
        ] {
            put(d, &format!("/tmp/banIP-backup/{n}"), "x");
        }
        for (started, done) in [(0, 1), (i64::MAX, 0)] {
            put(
                d,
                super::super::STATE,
                &json!({ "run": { "action": "reload", "started": started } }).to_string(),
            );
            let st = call(&client, "status", json!({})).await;
            assert_eq!(st["run"]["done"], done, "since {started}");
        }
    }

    #[test]
    fn the_state_and_its_reason() {
        let of = |rt: Option<&str>, st: &Value| state_of(true, "router", rt, st, false, false);
        let none = json!({});
        assert_eq!(
            state_of(true, "ap", Some("active"), &none, true, true).0,
            "ap"
        );
        assert_eq!(of(Some("processing"), &none).0, "updating");
        assert_eq!(
            state_of(true, "router", None, &none, false, true).0,
            "updating"
        );
        assert_eq!(of(None, &none), ("stopped", Value::Null));
        assert_eq!(of(Some("error"), &none), ("error", Value::Null));
        for (st, why) in [
            (
                json!({ "last": { "ok": false, "error": "download" } }),
                "download",
            ),
            (
                json!({ "last": { "ok": false }, "error": { "message": "no nft" } }),
                "no nft",
            ),
        ] {
            assert_eq!(of(None, &st), ("error", json!(why)));
        }
    }

    #[tokio::test]
    async fn everything_the_settings_page_reads() {
        let dir = blocking();
        let d = dir.path();
        put(
            d,
            "/etc/config/milkflint",
            "config mode 'mode'\n\toption mode 'router'\nconfig banip 'banip'\n\
             \toption schedule 'weekly'\n\toption managed_udp '1'\n\tlist managed_ports '443'\n",
        );
        put(
            d,
            "/etc/config/wireless",
            "config wifi-device 'radio0'\nconfig wifi-device 'radio1'\n\toption country 'SE'\n",
        );
        put(
            d,
            "/etc/config/network",
            "config interface 'wg_in'\n\toption proto 'wireguard'\n\toption listen_port '51820'\n",
        );
        put(
            d,
            "/etc/config/firewall",
            "config zone\n\toption name 'lan'\n\tlist network 'lan'\n",
        );
        put(
            d,
            super::super::OWN_FEEDS,
            r#"{ "feeds": { "mine": { "url_4": "https://a.example/l", "rule": "feed 1", "descr": "Mine" } } }"#,
        );
        exe(d, "/usr/bin/curl");
        put(d, super::super::INSTALL, r#"{ "busy": true }"#);
        let (fake, _s, client) = served(d, FakeRunner::new()).await;
        let _system = with_system(&fake).await;
        let c = call(&client, "config", json!({})).await;
        for (key, value) in [
            ("installed", json!(true)),
            (
                "milkflint",
                json!({ "schedule": "weekly", "time": "04:00", "day": "0", "preset": "off" }),
            ),
            (
                "managed",
                json!({ "ports": ["443"], "udp": true, "wireguard": ["51820"] }),
            ),
            (
                "countries",
                json!([
                    { "code": "de", "region": "RIPE", "name": "Germany" },
                    { "code": "fr", "region": "RIPE", "name": "France" },
                ]),
            ),
            ("known", json!({ "debl.v4": 12, "debl.v6": 0 })),
            ("cpus", json!(2)),
            ("wifi_country", json!("se")),
            (
                "inside",
                json!([{ "iface": "lan", "zone": "lan", "net": "192.168.1.0/24" }]),
            ),
            (
                "tools",
                json!({ "msmtp": false, "conntrack": false, "curl": true, "wget": false }),
            ),
            ("install", json!({ "busy": true })),
            ("cgi", json!(false)),
            ("mode", json!("router")),
            ("enabled", json!(true)),
        ] {
            assert_eq!(c[key], value, "{key}");
        }
        assert_eq!(c["options"]["ban_feed"], json!(["debl", "country", "gone"]));
        assert_eq!(c["custom"]["own"], json!(["mine"]));
        let names: Vec<_> = c["catalogue"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].clone())
            .collect();
        assert!(names.contains(&json!("debl")), "{names:?}");
        std::fs::remove_file(d.join("etc/init.d/banip")).unwrap();
        assert_eq!(
            call(&client, "config", json!({})).await,
            json!({ "installed": false })
        );
    }

    /// Changed lists: their memory looked at, saved, the changed lists'
    /// downloads dropped so they are fetched again, and banIP restarted.
    #[tokio::test]
    async fn changed_lists_are_saved_and_loaded() {
        let dir = blocking();
        let d = dir.path();
        for n in ["banIP.country.de.v4.gz", "banIP.debl.v4.gz"] {
            put(d, &format!("/tmp/banIP-backup/{n}"), "x");
        }
        let fake = FakeRunner::new()
            .answer("/sbin/uci batch", Output::ok(""))
            .answer("/sbin/uci batch", Output::ok(""));
        let (_u, _s, client) = served(d, fake.clone()).await;
        let r = call(
            &client,
            "set",
            json!({
                "options": {
                    "ban_country": ["fr"], "ban_region": null, "ban_feed": ["debl", "country"],
                    "ban_loglimit": "0050", "ban_backupdir": null, "ban_protov4": "1",
                },
                "milkflint": { "time": "05:00" },
            }),
        )
        .await;
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["action"], "restart");
        assert_eq!(
            r["changed"],
            json!(["ban_country", "ban_region", "ban_feed", "ban_loglimit"])
        );
        assert_eq!(r["memory"]["ok"], true);
        let ran = fake.seen();
        assert_eq!(
            ran.iter().map(Cmd::display).collect::<Vec<_>>(),
            [
                "/sbin/uci batch",
                "/etc/init.d/milkflint-banip reload",
                "/usr/libexec/milkflint/banip-action restart",
            ]
        );
        assert_eq!(
            ran[0].stdin_text(),
            "delete banip.global.ban_country\nadd_list banip.global.ban_country='fr'\n\
             delete banip.global.ban_region\n\
             set banip.global.ban_feed='debl'\n\
             add_list banip.global.ban_feed='country'\n\
             set banip.global.ban_loglimit='50'\n\
             set milkflint.banip=banip\nset milkflint.banip.time='05:00'\n\
             commit banip\ncommit milkflint\n"
        );
        assert!(!d.join("tmp/banIP-backup/banIP.country.de.v4.gz").exists());
        assert!(d.join("tmp/banIP-backup/banIP.debl.v4.gz").exists());

        // MilkFlint's own setting alone: its init is asked, banIP runs on
        let r = call(&client, "set", json!({ "milkflint": { "time": "06:00" } })).await;
        assert_eq!(
            r,
            json!({ "ok": true, "action": null, "changed": [], "memory": null })
        );
        assert_eq!(seen(&fake).len(), 5);
        // nothing changed: nobody is asked
        let r = call(&client, "set", json!({ "options": { "ban_protov4": "1" } })).await;
        assert_eq!(r["changed"], json!([]));
        assert_eq!(seen(&fake).len(), 5, "{:?}", seen(&fake));
    }

    #[tokio::test]
    async fn settings_banip_or_the_router_cannot_take() {
        let dir = blocking();
        let d = dir.path();
        let runner = FakeRunner::new();
        let (_u, _s, client) = served(d, runner.clone()).await;
        let set = |options: Value, ours: Value| {
            call(
                &client,
                "set",
                json!({ "options": options, "milkflint": ours }),
            )
        };
        let many: Map<String, Value> = (0..201).map(|i| (i.to_string(), json!("1"))).collect();
        assert_eq!(
            set(Value::Object(many), json!({})).await,
            json!({ "error": "args" })
        );
        assert_eq!(
            set(json!({}), json!({ "time": "25:00", "other": "1" })).await,
            json!({ "error": "invalid", "problems": [
                { "field": "milkflint.time", "reason": "format" },
                { "field": "milkflint.other", "reason": "unknown" },
            ] })
        );
        // allowlist-only mode with an empty allowlist: nothing would get through
        put(
            d,
            super::super::ALLOWLIST,
            "# milkflint: nothing of yours\n",
        );
        let only = json!({ "ban_allowlistonly": "1" });
        assert_eq!(
            set(only.clone(), json!({})).await,
            json!({ "error": "allowlist_empty" })
        );
        // the lists need more memory than there is
        put(
            d,
            "/proc/meminfo",
            "MemTotal: 493076 kB\nMemAvailable: 100000 kB\n",
        );
        let r = set(json!({ "ban_feed": ["debl"], "ban_cores": "1" }), json!({})).await;
        assert_eq!(r["error"], "memory");
        assert_eq!(r["memory"]["ok"], false);
        // the last run's 12 addresses
        assert_eq!(r["memory"]["entries"], 12);
        assert!(r["memory"]["load_kb"].as_i64().unwrap() > 30_000, "{r}");
        assert_eq!(seen(&runner), Vec::<String>::new());

        // an address of your own on the allowlist, and it may be on
        put(d, super::super::ALLOWLIST, "192.0.2.1\n");
        assert_eq!(set(only, json!({})).await, json!({ "error": "write" }));
    }

    /// A rules file with a pattern musl refuses, on either side.
    #[tokio::test]
    async fn a_broken_rules_file_is_no_check_passed() {
        for (rules, set) in [
            (
                r#"{ "options": { "a": { "type": "string", "pattern": "(" } } }"#,
                json!({ "options": { "a": "x" } }),
            ),
            (
                r#"{ "milkflint": { "a": { "type": "string", "pattern": "(" } } }"#,
                json!({ "milkflint": { "a": "x" } }),
            ),
        ] {
            let dir = router();
            put(
                dir.path(),
                "/usr/libexec/milkflint/banip-options.json",
                rules,
            );
            let runner = FakeRunner::new();
            let (_u, _s, client) = served(dir.path(), runner.clone()).await;
            assert_eq!(
                call(&client, "set", set).await,
                json!({ "error": "internal" })
            );
            assert_eq!(seen(&runner), Vec::<String>::new());
        }
    }

    #[tokio::test]
    async fn turned_on_and_off() {
        let dir = router();
        let d = dir.path();
        let runner = FakeRunner::new()
            .answer("/sbin/uci batch", Output::ok(""))
            .answer("/sbin/uci batch", Output::ok(""));
        let (_u, _s, client) = served(d, runner.clone()).await;
        let done = json!({ "ok": true });
        assert_eq!(call(&client, "enable", json!({ "on": true })).await, done);
        assert_eq!(call(&client, "enable", json!({ "on": false })).await, done);
        assert_eq!(
            seen(&runner),
            [
                "/sbin/uci batch",
                "/bin/sh -c '/etc/init.d/milkflint-banip' 'enable'; '/etc/init.d/milkflint-banip' 'restart'",
                "/sbin/uci batch",
                "/usr/sbin/nft delete table inet banIP",
                "/bin/sh -c '/etc/init.d/banip' 'stop'; '/usr/sbin/nft' 'delete' 'table' 'inet' 'banIP'; \
                 '/etc/init.d/banip' 'disable'; '/etc/init.d/milkflint-banip' 'reload'",
            ]
        );
        // an access point blocks nothing; without banIP there is nothing to turn on
        put(
            d,
            "/etc/config/milkflint",
            "config mode 'mode'\n\toption mode 'ap'\n",
        );
        assert_eq!(
            call(&client, "enable", json!({ "on": true })).await,
            json!({ "error": "access_point" })
        );
        std::fs::remove_file(d.join("etc/init.d/banip")).unwrap();
        assert_eq!(
            call(&client, "enable", json!({ "on": true })).await,
            json!({ "error": "not_installed" })
        );
        assert_eq!(seen(&runner).len(), 5);
    }

    #[tokio::test]
    async fn runs_asked_for() {
        let dir = router();
        let d = dir.path();
        let runner = FakeRunner::new().answer(TABLE, Output::ok(""));
        let (_u, _s, client) = served(d, runner.clone()).await;
        let action = |name: &str| call(&client, "action", json!({ "name": name }));
        let error = |why: &str| json!({ "error": why });
        assert_eq!(action("stop").await, error("action"));
        // off: only a report of rules that are still there
        assert_eq!(action("reload").await, error("off"));
        assert_eq!(action("report").await, json!({ "ok": true }));
        assert_eq!(action("report").await, error("off"));
        let on = "config banip 'global'\n\toption ban_enabled '1'\n";
        put(d, "/etc/config/banip", on);
        assert_eq!(action("restart").await, json!({ "ok": true }));
        put(
            d,
            "/etc/config/milkflint",
            "config mode 'mode'\n\toption mode 'ap'\n",
        );
        assert_eq!(action("restart").await, error("access_point"));
        let started = seen(&runner);
        assert_eq!(
            started
                .iter()
                .filter(|c| !c.starts_with(TABLE))
                .collect::<Vec<_>>(),
            [
                "/usr/libexec/milkflint/banip-action report",
                "/usr/libexec/milkflint/banip-action restart",
            ]
        );
    }

    /// `uci` can't save (a full flash): said, and banIP isn't started,
    /// stopped or restarted as if it had.
    #[tokio::test]
    async fn a_change_that_is_not_saved_is_said_and_not_made() {
        let dir = router();
        let runner = FakeRunner::new();
        let (_u, _s, client) = served(dir.path(), runner.clone()).await;
        let refused = json!({ "error": "write" });
        for on in [true, false] {
            assert_eq!(call(&client, "enable", json!({ "on": on })).await, refused);
        }
        let set = json!({ "options": { "ban_loglimit": "50" }, "milkflint": { "time": "05:00" } });
        assert_eq!(call(&client, "set", set).await, refused);
        let undone = "/sbin/uci revert banip";
        assert_eq!(
            seen(&runner),
            [
                "/sbin/uci batch",
                undone,
                "/sbin/uci batch",
                undone,
                "/sbin/uci batch",
                undone,
                "/sbin/uci revert milkflint",
            ]
        );
    }

    #[test]
    fn filtering_depends_on_rules_even_when_the_service_exits() {
        let state =
            |loaded, running| state_of(true, "router", Some("active"), &json!({}), loaded, running);
        assert_eq!(state(true, false), ("protecting", Value::Null));
        assert_eq!(state(true, true), ("protecting", Value::Null));
        assert_eq!(state(false, true), ("error", json!("table_missing")));
        assert_eq!(state(false, false), ("error", json!("table_missing")));
    }

    #[test]
    fn backups() {
        for ok in [
            "banIP.debl.v4.gz",
            "banIP.country.de.v6.gz",
            "banIP.allowlist.v4.gz",
        ] {
            assert!(backup_name(ok), "{ok}");
        }
        for bad in [
            "banIP.debl.v5.gz",
            "banIP..v4.gz",
            "banIP.a.b.c.v4.gz",
            "banIP.Debl.v4.gz",
            "x.debl.v4.gz",
            "banIP.debl.v4",
        ] {
            assert!(!backup_name(bad), "{bad}");
        }
    }

    #[test]
    fn own_entries() {
        assert_eq!(
            own_allowed(
                "1.2.3.4\n192.168.1.0/24  # milkflint: inside network lan\n5.6.7.8 # uplink added on x\n# c\nexample.com\n"
            ),
            2
        );
    }

    /// Its folders elsewhere, one family alone, a region with no country of
    /// its own: what the page and a run's progress go by.
    #[tokio::test]
    async fn folders_and_choices_of_ones_own() {
        let dir = blocking();
        let d = dir.path();
        let config = read(d, "/etc/config/banip")
            .replace("ban_protov6 '1'", "ban_protov6 '0'")
            .replace("list ban_region 'RIPE'", "list ban_region 'ARIN'");
        let own = "\toption ban_reportdir '/mnt/report'\n\toption ban_backupdir '/mnt/backup'\n";
        put(d, "/etc/config/banip", &(config + own));
        put(
            d,
            "/mnt/report/ban_report.jsn",
            r#"{ "sets": { "debl.v4": { "cnt_elements": "7" } } }"#,
        );
        put(d, "/mnt/backup/banIP.debl.v4.gz", "x");
        put(
            d,
            super::super::STATE,
            &json!({ "run": { "action": "reload", "started": 0 } }).to_string(),
        );
        let banip = Banip::new(milkflint_sys::Host::new(
            milkflint_sys::Root::at(d),
            FakeRunner::new(),
            milkflint_sys::FakeClock::new(NOW),
        ));
        let conf = Conf::load(&banip.root, &["banip"]);
        assert_eq!(
            Value::Object(banip.known_counts(&conf)),
            json!({ "debl.v4": 7 })
        );
        assert_eq!(banip.as_codes(&conf), ["de"]);
        let run = json!({ "action": "reload", "started": 0 });
        assert_eq!(banip.progress(&conf, &run).await, (1, 2));
    }

    /// Ours alone, one of them as it was: only what changed is written, in
    /// the section there is.
    #[tokio::test]
    async fn a_schedule_changed() {
        let dir = router();
        let d = dir.path();
        put(
            d,
            "/etc/config/milkflint",
            "config banip 'banip'\n\toption schedule 'weekly'\n\toption time '05:00'\n",
        );
        let fake = FakeRunner::new().answer("/sbin/uci batch", Output::ok(""));
        let (_u, _s, client) = served(d, fake.clone()).await;
        let ours = json!({ "milkflint": { "schedule": "daily", "time": "05:00" } });
        assert_eq!(call(&client, "set", ours).await["ok"], true);
        assert_eq!(
            fake.seen()[0].stdin_text(),
            "set milkflint.banip.schedule='daily'\ncommit milkflint\n"
        );
    }
}
