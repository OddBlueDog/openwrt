//! `status`, `config`, `set`, `enable`, `action`: banIP's state for the
//! page and the Dashboard, its settings, its runs.

use std::sync::Arc;

use milkflint_core::uc::Num;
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
        let text = self.read(super::CUSTOM).unwrap_or_default();
        feeds::catalogue(&self.builtin_feeds(), &self.own_feeds(), &text)
    }

    /// `countries()`.
    pub fn countries(&self) -> Vec<Value> {
        status::countries(&self.read(super::COUNTRIES).unwrap_or_default())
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
        let dir = match conf.get("banip", "global", "ban_reportdir") {
            Value::Null => "/tmp/banIP-report".to_owned(),
            v => uc::template(Some(&v)),
        };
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
            let n = uc::plus(Some(&uc::or(uc::get(Some(v), "cnt_elements"), json!(0))));
            drop(out.insert(k.clone(), uc::num(n)));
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
        let mut fams = Vec::new();
        if o.get("ban_protov4").and_then(Value::as_str) == Some("1") {
            fams.push("4");
        }
        if o.get("ban_protov6").and_then(Value::as_str) == Some("1") {
            fams.push("6");
        }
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
            for v in &fams {
                if uc::truthy(x.get(format!("url_{v}").as_str())) {
                    expected = expected.saturating_add(1);
                }
            }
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

fn str_of(v: &Value) -> Option<&str> {
    v.as_str()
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
    } else if loaded && running {
        "protecting"
    } else if rt_status == Some("active") && !loaded {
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
    let rt_status = uc::get(Some(&rt), "status").and_then(str_of);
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
    let dump = Banip::<R>::dump(call.bus()).await;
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
        .get(k_cores())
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
        split: match o.get("ban_splitsize") {
            None | Some(Value::Null) => Num::Int(0),
            v => uc::plus(v),
        },
        cores,
        v4: s("ban_protov4") != Some("0") || s("ban_autodetect") != Some("0"),
        v6: s("ban_protov6") != Some("0") || s("ban_autodetect") != Some("0"),
    }
}

const fn k_cores() -> &'static str {
    "ban_cores"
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

/// banIP's options and MilkFlint's own written (`uci batch`, committed);
/// whether any of MilkFlint's changed.
async fn save<R: Runner + 'static>(
    s: &Banip<R>,
    conf: &Conf,
    after: &Map<String, Value>,
    changed: &[String],
    ours: &Map<String, Value>,
) -> bool {
    let mut batch = Batch::new();
    for name in changed {
        match after.get(name) {
            None | Some(Value::Null) => {
                let _: &mut Batch = batch.delete("banip", "global", Some(name));
            }
            Some(Value::Array(items)) if items.is_empty() => {
                let _: &mut Batch = batch.delete("banip", "global", Some(name));
            }
            Some(Value::Array(items)) => {
                let values: Vec<String> = items.iter().map(|v| uc::template(Some(v))).collect();
                let _: &mut Batch = batch.set_list_as_ucode(
                    "banip",
                    "global",
                    name,
                    &values,
                    conf.pkg("banip")
                        .and_then(|p| p.get("global", name))
                        .is_some(),
                );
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
    if let Err(e) = batch.apply(&*s.runner).await {
        tracing::warn!("milkflint.banip: saving: {e}");
    }
    ours_changed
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
        let is_list = spec
            .option(name)
            .and_then(|o| o.get("type"))
            .and_then(Value::as_str)
            == Some("list");
        let value = match v {
            Value::Null if is_list => json!([]),
            other => other.clone(),
        };
        drop(after.insert(name.clone(), value));
    }
    let same = |x: Option<&Value>, y: Option<&Value>| {
        milkflint_core::ucjson::to_string(x.unwrap_or(&Value::Null))
            == milkflint_core::ucjson::to_string(y.unwrap_or(&Value::Null))
    };
    let changed: Vec<String> = wanted
        .keys()
        .filter(|k| !same(before.get(*k), after.get(*k)))
        .cloned()
        .collect();
    let opt = |m: &Map<String, Value>, k: &str| m.get(k).and_then(Value::as_str).map(str::to_owned);
    // allowlist-only mode blocks everything the allowlist doesn't hold
    let urls = after
        .get("ban_allowurl")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if opt(&after, "ban_allowlistonly").as_deref() == Some("1")
        && opt(&before, "ban_allowlistonly").as_deref() != Some("1")
        && own_allowed(&s.read(super::ALLOWLIST).unwrap_or_default()) == 0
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
    let ours_changed = save(&s, &conf, &after, &changed, &ours).await;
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
    let action = if !restart.is_empty()
        && opt(&after, "ban_enabled").as_deref() == Some("1")
        && conf_now.mode() != "ap"
    {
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
    if let Err(e) = batch.apply(&*s.runner).await {
        tracing::warn!("milkflint.banip: saving: {e}");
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
    call: Call,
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
    if name == "report" && !Banip::<R>::service_running(call.bus()).await {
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
    reason = "tests"
)]
mod tests {
    use super::*;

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
}
