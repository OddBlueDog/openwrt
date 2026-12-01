//! The page's own feeds (`feed`, `feed_test`), an address's registry record
//! (`lookup`), ending open connections (`flush`), extra packages (`install`),
//! and banIP's e-mail settings (`mail_get`, `mail_set`, `mail_test`).

use std::sync::Arc;
use std::time::Duration;

use milkflint_core::{SecretString, ucjson};
use milkflint_sys::uci::Batch;
use milkflint_sys::{Cmd, Runner};
use milkflint_ubus::{Bus, Call};
use serde_json::{Map, Value, json};
use zeroize::Zeroizing;

use super::{
    Banip, CUSTOM, Conf, DIR, INIT, INSTALL, INSTALLER, LOOKUPS, MSMTPRC, OWN_FEEDS, fail, ok,
    str_max,
};
use crate::banip::model::{self, drops, feeds, lists, mail, uc};
use crate::banip::wire;

const UCLIENT_FETCH: &str = "/bin/uclient-fetch";
const GUNZIP: &str = "/bin/gunzip";
const CONNTRACK: &str = "/usr/sbin/conntrack";
const MSMTP: &str = "/usr/bin/msmtp";
const FEED_MAX_RAW: usize = 2 * 1024 * 1024;
const FEED_MAX_GUNZIP: usize = 4 * 1024 * 1024;
const RDAP_MAX: usize = 262_144;

const FEED_LIST_OPTIONS: [&str; 6] = [
    "ban_feed",
    "ban_feedin",
    "ban_feedout",
    "ban_feedinout",
    "ban_feedreset",
    "ban_feedcomplete",
];

impl<R: Runner + 'static> Banip<R> {
    /// Writes `banip.custom.feeds` from banIP's catalogue plus the page's
    /// own feeds, unless it was edited by hand (or `force` is set).
    pub fn sync_custom(&self, force: bool) -> &'static str {
        let mut own = self.own_feeds();
        let text = self.read(CUSTOM).unwrap_or_default();
        if !force && feeds::custom_state(&own, &text) == "edited" {
            return "edited";
        }
        let want = feeds::custom_text(&self.builtin_feeds(), &own);
        if want != text && !self.write(CUSTOM, &want, 0o644) {
            return "error";
        }
        let h = if want.is_empty() {
            Value::Null
        } else {
            json!(feeds::hash(&want))
        };
        drop(own.insert("hash".into(), h));
        self.mkdir("/etc/milkflint");
        let mut own_text = ucjson::to_string_pretty(&Value::Object(own));
        own_text.push('\n');
        let _: bool = self.write(OWN_FEEDS, &own_text, 0o644);
        if want.is_empty() { "builtin" } else { "ours" }
    }

    fn write_own_feeds(&self, own: &Map<String, Value>) {
        self.mkdir("/etc/milkflint");
        let mut text = ucjson::to_string_pretty(&Value::Object(own.clone()));
        text.push('\n');
        let _: bool = self.write(OWN_FEEDS, &text, 0o644);
    }

    async fn after_feed_change(&self, bus: &Bus, conf: &Conf, names: &[String]) -> Value {
        let selected = conf.list("banip", "global", "ban_feed");
        let hit: Vec<String> = names
            .iter()
            .filter(|n| selected.contains(n))
            .cloned()
            .collect();
        if !hit.is_empty()
            && conf.text("banip", "global", "ban_enabled").as_deref() == Some("1")
            && Self::service_running(bus).await
        {
            self.drop_backups(conf, &hit);
            self.background("restart");
            return json!("restart");
        }
        Value::Null
    }
}

fn own_map_mut(own: &mut Map<String, Value>) -> Option<&mut Map<String, Value>> {
    own.get_mut("feeds").and_then(Value::as_object_mut)
}

fn differs_from_builtin(builtin: &Map<String, Value>, name: &str, f: &Value) -> bool {
    builtin
        .get(name)
        .filter(|v| uc::truthy(*v))
        .is_none_or(|b| ucjson::to_string(b) != ucjson::to_string(f))
}

async fn feed_set<R: Runner + 'static>(
    s: &Banip<R>,
    bus: &Bus,
    conf: &Conf,
    mut own: Map<String, Value>,
    state: &str,
    a: wire::FeedArgs,
) -> Value {
    let name_val = a.name.as_deref().map(|n| json!(n));
    if let Some(why) = feeds::check_feed(name_val.as_ref(), a.feed.as_ref()) {
        return fail("invalid", json!({ "field": why }));
    }
    if state == "edited" {
        return fail("edited", json!({}));
    }
    let name = a.name.unwrap_or_default();
    if let Some(m) = own_map_mut(&mut own) {
        drop(m.insert(name.clone(), a.feed.unwrap_or(Value::Null)));
    }
    s.write_own_feeds(&own);
    if s.sync_custom(true) == "error" {
        return fail("write", json!({}));
    }
    let action = s.after_feed_change(bus, conf, &[name]).await;
    ok(json!({ "action": action }))
}

async fn feed_remove<R: Runner + 'static>(
    s: &Banip<R>,
    bus: &Bus,
    conf: &Conf,
    mut own: Map<String, Value>,
    state: &str,
    a: wire::FeedArgs,
) -> Value {
    let Some(name) = str_max(a.name.as_deref(), 15) else {
        return fail("name", json!({}));
    };
    let present = own
        .get("feeds")
        .and_then(Value::as_object)
        .and_then(|m| m.get(name))
        .is_some_and(uc::truthy);
    if !present {
        return fail("name", json!({}));
    }
    if state == "edited" {
        return fail("edited", json!({}));
    }
    if let Some(m) = own_map_mut(&mut own) {
        drop(m.shift_remove(name));
    }
    s.write_own_feeds(&own);
    if s.sync_custom(true) == "error" {
        return fail("write", json!({}));
    }
    let is_builtin = s.builtin_feeds().get(name).is_some_and(uc::truthy);
    if !is_builtin {
        let mut batch = Batch::new();
        for opt in FEED_LIST_OPTIONS {
            let list = conf.list("banip", "global", opt);
            if list.iter().any(|x| x == name) {
                let rest: Vec<String> = list.into_iter().filter(|x| x != name).collect();
                if rest.is_empty() {
                    let _: &mut Batch = batch.delete("banip", "global", Some(opt));
                } else {
                    let _: &mut Batch =
                        batch.set_list_as_ucode("banip", "global", opt, &rest, true);
                }
            }
        }
        if !batch.is_empty()
            && let Err(e) = batch.apply(&*s.runner).await
        {
            tracing::warn!("milkflint.banip: saving: {e}");
        }
    }
    let conf_now = Conf::load(&s.root, &["banip"]);
    let action = s
        .after_feed_change(bus, &conf_now, &[name.to_owned()])
        .await;
    ok(json!({ "action": action }))
}

async fn feed_import<R: Runner + 'static>(
    s: &Banip<R>,
    bus: &Bus,
    conf: &Conf,
    mut own: Map<String, Value>,
    state: &str,
    a: wire::FeedArgs,
) -> Value {
    if state == "edited" {
        return fail("edited", json!({}));
    }
    let Some(text) = str_max(a.text.as_deref(), 512 * 1024) else {
        return fail("text", json!({}));
    };
    let Ok(Value::Object(j)) = ucjson::parse(text) else {
        return fail("json", json!({}));
    };
    if j.is_empty() || j.len() > 500 {
        return fail("json", json!({}));
    }
    let builtin = s.builtin_feeds();
    let mut take = Map::new();
    for (name, f) in j {
        if let Some(why) = feeds::check_feed(Some(&json!(name)), Some(&f)) {
            return fail("invalid", json!({ "name": name, "field": why }));
        }
        if differs_from_builtin(&builtin, &name, &f) {
            drop(take.insert(name, f));
        }
    }
    let imported: Vec<String> = take.keys().cloned().collect();
    if let Some(m) = own_map_mut(&mut own) {
        for (n, f) in take {
            drop(m.insert(n, f));
        }
    }
    s.write_own_feeds(&own);
    if s.sync_custom(true) == "error" {
        return fail("write", json!({}));
    }
    let action = s.after_feed_change(bus, conf, &imported).await;
    ok(json!({ "imported": imported, "action": action }))
}

fn feed_adopt<R: Runner + 'static>(s: &Banip<R>, mut own: Map<String, Value>) -> Value {
    let text = s.read(CUSTOM).unwrap_or_default();
    let Ok(Value::Object(j)) = ucjson::parse(&text) else {
        return fail("json", json!({}));
    };
    let builtin = s.builtin_feeds();
    let mut kept = Map::new();
    for (name, f) in j {
        if feeds::check_feed(Some(&json!(name)), Some(&f)).is_none()
            && differs_from_builtin(&builtin, &name, &f)
        {
            drop(kept.insert(name, f));
        }
    }
    let names: Vec<String> = kept.keys().cloned().collect();
    drop(own.insert("feeds".into(), Value::Object(kept)));
    s.write_own_feeds(&own);
    if s.sync_custom(true) == "error" {
        return fail("write", json!({}));
    }
    ok(json!({ "own": names }))
}

pub(super) async fn feed<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    call: Call,
    a: wire::FeedArgs,
) -> Value {
    let _guard = s.mutating.lock().await;
    let op = a.op.as_deref().unwrap_or_default();
    let conf = Conf::load(&s.root, &["banip"]);
    let mut own = s.own_feeds();
    let state = feeds::custom_state(&own, &s.read(CUSTOM).unwrap_or_default());
    match op {
        "set" => feed_set(&s, call.bus(), &conf, own, state, a).await,
        "remove" => feed_remove(&s, call.bus(), &conf, own, state, a).await,
        "import" => feed_import(&s, call.bus(), &conf, own, state, a).await,
        "adopt" => feed_adopt(&s, own),
        "reset" => {
            drop(own.insert("feeds".into(), json!({})));
            s.write_own_feeds(&own);
            if s.sync_custom(true) == "error" {
                fail("write", json!({}))
            } else {
                ok(json!({}))
            }
        }
        _ => fail("op", json!({})),
    }
}

pub(super) async fn feed_test<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::FeedTestArgs,
) -> Value {
    let mut f = Map::new();
    drop(f.insert(
        "url_4".into(),
        a.url.as_ref().map_or(Value::Null, |u| json!(u)),
    ));
    drop(f.insert(
        "rule".into(),
        a.rule.as_ref().map_or(Value::Null, |r| json!(r)),
    ));
    drop(f.insert("descr".into(), json!("test")));
    if let Some(fl) = a.flag.as_deref().filter(|fl| !fl.is_empty()) {
        drop(f.insert("flag".into(), json!(fl)));
    }
    let f_val = Value::Object(f);
    if let Some(why) = feeds::check_feed(Some(&json!("test")), Some(&f_val)) {
        return fail("invalid", json!({ "field": why }));
    }
    let url = a.url.as_deref().unwrap_or_default();
    let rule = a.rule.as_deref().unwrap_or_default();
    let gz = a
        .flag
        .as_deref()
        .is_some_and(|fl| fl.split(' ').any(|w| w == "gz"));
    s.mkdir(DIR);
    let out = s
        .runner
        .run(
            Cmd::new(UCLIENT_FETCH)
                .args(["-q", "--timeout=15", "-O", "-", url])
                .max_stdout(FEED_MAX_RAW)
                .timeout(Duration::from_secs(20)),
        )
        .await;
    let Ok(out) = out else {
        return ok(json!({ "reachable": false, "error": "empty", "bytes": 0 }));
    };
    let got = out.stdout.len();
    if got == 0 {
        let msg = uc::trim(&out.stderr_text()).to_owned();
        let err = milkflint_core::uc::substr(&msg, 0, Some(300));
        return ok(json!({
            "reachable": false,
            "error": if err.is_empty() { "empty" } else { &err },
            "bytes": 0,
        }));
    }
    let text = if gz {
        s.runner
            .run(
                Cmd::new(GUNZIP)
                    .arg("-c")
                    .stdin(out.stdout)
                    .max_stdout(FEED_MAX_GUNZIP)
                    .timeout(Duration::from_secs(15)),
            )
            .await
            .map_or_else(|_| String::new(), |o| uc::trim(&o.stdout_text()).to_owned())
    } else {
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let counts = feeds::count_rule(&text, rule);
    let mut reply = json!({
        "reachable": true,
        "bytes": got,
        "truncated": got >= FEED_MAX_RAW,
    });
    if let (Some(dst), Value::Object(src)) = (reply.as_object_mut(), counts) {
        dst.extend(src);
        drop(dst.insert("rc".into(), json!(0)));
    }
    ok(reply)
}

pub(super) async fn lookup<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::AddressArgs,
) -> Value {
    let Some(addr) =
        str_max(a.address.as_deref(), 64).filter(|x| !x.contains('/') && lists::cidr(x).is_some())
    else {
        return fail("address", json!({}));
    };
    let mut cache = match s.read_json(LOOKUPS) {
        Some(Value::Object(o)) => o,
        _ => Map::new(),
    };
    let now = s.now();
    if let Some(hit) = cache.get(addr).filter(|v| uc::truthy(*v)) {
        let at = uc::plus(uc::get(Some(hit), "at")).as_f64();
        #[allow(clippy::cast_precision_loss, reason = "seconds since 1970")]
        let age = now as f64 - at;
        if age < 86_400.0 {
            return ok(hit.clone());
        }
    }
    s.mkdir(DIR);
    let url = format!("https://rdap.db.ripe.net/ip/{addr}");
    let out = s
        .cmd(
            Cmd::new(UCLIENT_FETCH)
                .args(["-q", "--timeout=10", "-O", "-", &url])
                .max_stdout(RDAP_MAX)
                .timeout(Duration::from_secs(15)),
        )
        .await;
    let j = model::json_or_null(&out);
    if !j.is_object() {
        return fail("lookup", json!({}));
    }
    let r = drops::lookup_record(&j, addr, s.now());
    drop(cache.insert(addr.to_owned(), r.clone()));
    let kept = drops::keep_newest(&cache);
    let _: bool = s.write(LOOKUPS, &ucjson::to_string(&Value::Object(kept)), 0o644);
    ok(r)
}

/// Parses `src=<a1> dst=<a2> ... src=<a3> dst=<a4>` from a line of
/// `/proc/net/nf_conntrack`.
pub(crate) fn conntrack_addrs(line: &str) -> Option<(&str, &str, &str, &str)> {
    let l = uc::c_str(line);
    let addr_char =
        |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c) || matches!(c, b'.' | b':');
    let next_pair = |from: usize| -> Option<(usize, &str, &str)> {
        let mut pos = from;
        while let Some(i) = l.get(pos..).and_then(|r| r.find("src=")) {
            let s_start = pos.saturating_add(i).saturating_add(4);
            let s_rest = l.get(s_start..).unwrap_or_default();
            let s_len = s_rest.bytes().take_while(|c| addr_char(*c)).count();
            if s_len > 0 {
                let after_s = s_start.saturating_add(s_len);
                if l.get(after_s..after_s.saturating_add(5)) == Some(" dst=") {
                    let d_start = after_s.saturating_add(5);
                    let d_rest = l.get(d_start..).unwrap_or_default();
                    let d_len = d_rest.bytes().take_while(|c| addr_char(*c)).count();
                    if d_len > 0 && l.as_bytes().get(d_start.saturating_add(d_len)) == Some(&b' ') {
                        return Some((
                            d_start.saturating_add(d_len).saturating_add(1),
                            s_rest.get(..s_len).unwrap_or_default(),
                            d_rest.get(..d_len).unwrap_or_default(),
                        ));
                    }
                }
            }
            pos = pos.saturating_add(i).saturating_add(1);
        }
        None
    };
    let (after_first, s1, d1) = next_pair(0)?;
    // greedy `.*`: the last `src=... dst=...` after the first pair
    let mut second = None;
    let mut pos = after_first;
    while let Some(i) = l.get(pos..).and_then(|r| r.find("src=")) {
        let s_start = pos.saturating_add(i).saturating_add(4);
        let s_rest = l.get(s_start..).unwrap_or_default();
        let s_len = s_rest.bytes().take_while(|c| addr_char(*c)).count();
        if s_len > 0 {
            let after_s = s_start.saturating_add(s_len);
            if l.get(after_s..after_s.saturating_add(5)) == Some(" dst=") {
                let d_start = after_s.saturating_add(5);
                let d_rest = l.get(d_start..).unwrap_or_default();
                let d_len = d_rest.bytes().take_while(|c| addr_char(*c)).count();
                if d_len > 0 {
                    second = Some((
                        s_rest.get(..s_len).unwrap_or_default(),
                        d_rest.get(..d_len).unwrap_or_default(),
                    ));
                }
            }
        }
        pos = pos.saturating_add(i).saturating_add(1);
    }
    let (s2, d2) = second?;
    Some((s1, d1, s2, d2))
}

/// `([0-9]+) flow entries have been deleted`.
pub(crate) fn deleted_flows(out: &str) -> i64 {
    let text = uc::c_str(out);
    let needle = " flow entries have been deleted";
    let Some(at) = text.find(needle) else {
        return 0;
    };
    let before = text.get(..at).unwrap_or_default();
    let digits_len = before.bytes().rev().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return 0;
    }
    let start = before.len().saturating_sub(digits_len);
    before
        .get(start..)
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0)
}

pub(super) async fn flush<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::AddressArgs,
) -> Value {
    let Some(addr) = str_max(a.address.as_deref(), 64) else {
        return fail("address", json!({}));
    };
    let Some(n) = lists::cidr(addr) else {
        return fail("address", json!({}));
    };
    if !s.root.is_executable(CONNTRACK) {
        return fail("no_conntrack", json!({}));
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    for line in s
        .read("/proc/net/nf_conntrack")
        .unwrap_or_default()
        .split('\n')
    {
        let Some((s1, d1, s2, d2)) = conntrack_addrs(line) else {
            continue;
        };
        if [s1, d1, s2, d2]
            .iter()
            .any(|ip| lists::overlaps(lists::cidr(ip).as_ref(), Some(&n)))
        {
            let pair = (s1.to_owned(), d1.to_owned());
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
        }
    }
    let mut ended: i64 = 0;
    for (src, dst) in &pairs {
        // conntrack prints the summary count on stderr
        let out = s
            .cmd(
                Cmd::new(CONNTRACK)
                    .args(["-D", "-s", src, "-d", dst])
                    .merge_stderr(),
            )
            .await;
        ended = ended.saturating_add(deleted_flows(&out));
    }
    ok(json!({ "ended": ended, "pairs": pairs.len() }))
}

pub(super) async fn install<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::InstallArgs,
) -> Value {
    let pkg = a.package.as_deref().unwrap_or_default();
    if pkg != "msmtp" && pkg != "conntrack" {
        return fail("package", json!({}));
    }
    if let Some(inst) = s.read_json(INSTALL)
        && uc::truthy(inst.get("busy"))
    {
        #[allow(clippy::cast_precision_loss, reason = "seconds since 1970")]
        let age = s.now() as f64 - uc::plus(inst.get("started")).as_f64();
        if age < 600.0 {
            return fail("busy", json!({}));
        }
    }
    s.start(Cmd::new(INSTALLER).arg(pkg));
    ok(json!({}))
}

pub(super) async fn mail_get<R: Runner + 'static>(s: Arc<Banip<R>>, _call: Call, (): ()) -> Value {
    let conf = Conf::load(&s.root, &["banip"]);
    let profile = conf
        .text("banip", "global", "ban_mailprofile")
        .unwrap_or_else(|| "ban_notify".into());
    let text = Zeroizing::new(s.read(MSMTPRC).unwrap_or_default());
    let installed = s.root.is_executable(MSMTP);
    mail::get(&text, &profile, installed)
}

pub(super) async fn mail_set<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::MailArgs,
) -> Value {
    let _guard = s.mutating.lock().await;
    let conf = Conf::load(&s.root, &["banip"]);
    let profile = conf
        .text("banip", "global", "ban_mailprofile")
        .unwrap_or_else(|| "ban_notify".into());
    let settings = mail::Settings {
        host: a.host.as_deref(),
        port: a.port,
        tls: a.tls.as_deref(),
        user: a.user.as_deref(),
        password: a.password.as_ref().map(SecretString::expose),
        from: a.from.as_deref(),
    };
    if let Some(field) = mail::check(&settings) {
        return fail(field, json!({}));
    }
    let old = Zeroizing::new(s.read(MSMTPRC).unwrap_or_default());
    let text = Zeroizing::new(mail::text(&old, &profile, &settings));
    if !s.write(MSMTPRC, &text, 0o600) {
        return fail("write", json!({}));
    }
    ok(json!({}))
}

pub(super) async fn mail_test<R: Runner + 'static>(s: Arc<Banip<R>>, call: Call, (): ()) -> Value {
    let conf = Conf::load(&s.root, &["banip"]);
    if !s.root.is_executable(MSMTP) {
        return fail("no_msmtp", json!({}));
    }
    if !uc::truthy(Some(&conf.get("banip", "global", "ban_mailreceiver"))) {
        return fail("no_receiver", json!({}));
    }
    if !Banip::<R>::service_running(call.bus()).await {
        return fail("off", json!({}));
    }
    s.start(Cmd::new(INIT).args(["report", "mail"]));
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
    fn conntrack_parsing() {
        let line = "ipv4     2 tcp      6 431999 ESTABLISHED src=192.168.1.20 dst=192.0.2.7 sport=51234 dport=9000 src=192.0.2.7 dst=203.0.113.1 sport=9000 dport=51234 [ASSURED] mark=0 use=2";
        assert_eq!(
            conntrack_addrs(line),
            Some(("192.168.1.20", "192.0.2.7", "192.0.2.7", "203.0.113.1"))
        );
        let v6 = "ipv6    10 tcp      6 100 ESTABLISHED src=2001:db8::1 dst=2001:db8::2 sport=1 dport=2 src=2001:db8::2 dst=2001:db8::1 sport=2 dport=1";
        assert_eq!(
            conntrack_addrs(v6),
            Some(("2001:db8::1", "2001:db8::2", "2001:db8::2", "2001:db8::1"))
        );
        assert_eq!(conntrack_addrs("not conntrack"), None);
        assert_eq!(
            deleted_flows("conntrack v1.4.8 (conntrack-tools): 3 flow entries have been deleted."),
            3
        );
        assert_eq!(deleted_flows("0 flow entries have been deleted"), 0);
        assert_eq!(deleted_flows("nothing"), 0);
    }
}
