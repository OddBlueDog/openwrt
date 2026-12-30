//! The page's own feeds (`feed`, `feed_test`), an address's registry record
//! (`lookup`), ending open connections (`flush`), extra packages (`install`),
//! and banIP's e-mail settings (`mail_get`, `mail_set`, `mail_test`).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::{SecretString, ucjson};
use milkflint_sys::uci::Batch;
use milkflint_sys::{Cmd, Runner};
use milkflint_ubus::Call;
use serde_json::{Map, Value, json};
use zeroize::Zeroizing;

use super::{
    Banip, CUSTOM, Conf, DIR, INIT, INSTALL, INSTALLER, LOOKUPS, MSMTPRC, OWN_FEEDS, fail, ok,
    str_max, with,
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
    /// Writes `banip.custom.feeds` again from banIP's catalogue and the
    /// page's own feeds, unless it was edited by hand.
    pub fn sync_custom(&self) {
        let own = self.own_feeds();
        let text = self.root.read_lossy(CUSTOM).unwrap_or_default();
        if feeds::custom_state(&own, &text) != "edited" && !self.save_feeds(feeds::own_list(&own)) {
            tracing::warn!("banip-sync: could not write banIP's feeds");
        }
    }

    /// Writes the page's own feeds, `mine` from now on, and banIP's file
    /// with them in it; `false`, and what was there before, when they can't
    /// be.
    fn save_feeds(&self, mine: Map<String, Value>) -> bool {
        let mut own = self.own_feeds();
        drop(own.insert("feeds".into(), Value::Object(mine)));
        let old = self.root.read_lossy(CUSTOM).unwrap_or_default();
        let want = feeds::custom_text(&self.builtin_feeds(), &own);
        if want != old && !self.write(CUSTOM, &want, 0o644) {
            return false;
        }
        let hash = (!want.is_empty()).then(|| feeds::hash(&want));
        drop(own.insert("hash".into(), json!(hash)));
        self.mkdir("/etc/milkflint");
        let mut text = ucjson::to_string_pretty(&Value::Object(own));
        text.push('\n');
        let saved = self.write(OWN_FEEDS, &text, 0o644);
        if !saved && want != old {
            // a file whose hash isn't noted counts as edited by hand
            let _: bool = self.write(CUSTOM, &old, 0o644);
        }
        saved
    }

    /// Has `mine` be the page's own feeds in place of those there were: in
    /// the files, and in banIP's settings, which no longer name one that is
    /// gone. Gives what was done for those in use; `None`, and all as it
    /// was, when it can't be saved.
    async fn replace_feeds(&self, conf: &Conf, mine: Map<String, Value>) -> Option<Value> {
        let builtin = self.builtin_feeds();
        let in_use = || feeds::in_use(&builtin, &self.root.read_lossy(CUSTOM).unwrap_or_default());
        let mut before = feeds::own_list(&self.own_feeds());
        before.extend(in_use());
        let files = [CUSTOM, OWN_FEEDS].map(|f| (f, self.root.read_bytes(f).ok().flatten()));
        if !self.save_feeds(mine) {
            return None;
        }
        let after = in_use();
        let mut batch = Batch::new();
        for opt in FEED_LIST_OPTIONS {
            let mut list = conf.list("banip", "global", opt);
            let all = list.len();
            list.retain(|name| after.contains_key(name) || !before.contains_key(name));
            if list.len() != all {
                // none left: the option goes with them
                let _: &mut Batch = batch.set_list_as_ucode("banip", "global", opt, &list, true);
            }
        }
        if !self.saved(&batch).await {
            for (file, was) in files {
                match was {
                    Some(b) => drop(self.root.write_atomic(file, &b, 0o644 & !self.umask)),
                    None => self.root.remove(file),
                }
            }
            return None;
        }
        // by the settings from before: one that was in use leaves the
        // firewall now, not at the next update
        let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
        let changed: Vec<String> = names
            .into_iter()
            .filter(|n| feeds::clean_feed(before.get(*n)) != feeds::clean_feed(after.get(*n)))
            .cloned()
            .collect();
        Some(self.after_feed_change(conf, &changed).await)
    }

    async fn after_feed_change(&self, conf: &Conf, names: &[String]) -> Value {
        let selected = conf.list("banip", "global", "ban_feed");
        let hit: Vec<String> = names
            .iter()
            .filter(|n| selected.contains(n))
            .cloned()
            .collect();
        if !hit.is_empty()
            && conf.text("banip", "global", "ban_enabled").as_deref() == Some("1")
            && self.table_loaded().await
        {
            self.drop_backups(conf, &hit);
            self.background("restart");
            return json!("restart");
        }
        Value::Null
    }
}

fn differs_from_builtin(builtin: &Map<String, Value>, name: &str, f: &Value) -> bool {
    builtin
        .get(name)
        .filter(|v| uc::truthy(*v))
        .is_none_or(|b| ucjson::to_string(b) != ucjson::to_string(f))
}

async fn feed_set<R: Runner + 'static>(
    s: &Banip<R>,
    conf: &Conf,
    mut mine: Map<String, Value>,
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
    drop(mine.insert(name.clone(), a.feed.unwrap_or(Value::Null)));
    if !s.save_feeds(mine) {
        return fail("write", json!({}));
    }
    let action = s.after_feed_change(conf, &[name]).await;
    ok(json!({ "action": action }))
}

async fn feed_remove<R: Runner + 'static>(
    s: &Banip<R>,
    conf: &Conf,
    mut mine: Map<String, Value>,
    state: &str,
    a: wire::FeedArgs,
) -> Value {
    let Some(name) = str_max(a.name.as_deref(), 15) else {
        return fail("name", json!({}));
    };
    if !mine.get(name).is_some_and(uc::truthy) {
        return fail("name", json!({}));
    }
    if state == "edited" {
        return fail("edited", json!({}));
    }
    drop(mine.shift_remove(name));
    let Some(action) = s.replace_feeds(conf, mine).await else {
        return fail("write", json!({}));
    };
    ok(json!({ "action": action }))
}

async fn feed_import<R: Runner + 'static>(
    s: &Banip<R>,
    conf: &Conf,
    mut mine: Map<String, Value>,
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
    mine.extend(take);
    if !s.save_feeds(mine) {
        return fail("write", json!({}));
    }
    let action = s.after_feed_change(conf, &imported).await;
    ok(json!({ "imported": imported, "action": action }))
}

async fn feed_adopt<R: Runner + 'static>(s: &Banip<R>, conf: &Conf) -> Value {
    let text = s.root.read_lossy(CUSTOM).unwrap_or_default();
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
    let Some(action) = s.replace_feeds(conf, kept).await else {
        return fail("write", json!({}));
    };
    ok(json!({ "own": names, "action": action }))
}

pub(super) async fn feed<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::FeedArgs,
) -> Value {
    let _guard = s.mutating.lock().await;
    let op = a.op.as_deref().unwrap_or_default();
    let conf = Conf::load(&s.root, &["banip"]);
    let own = s.own_feeds();
    let state = feeds::custom_state(&own, &s.root.read_lossy(CUSTOM).unwrap_or_default());
    let mine = feeds::own_list(&own);
    match op {
        "set" => feed_set(&s, &conf, mine, state, a).await,
        "remove" => feed_remove(&s, &conf, mine, state, a).await,
        "import" => feed_import(&s, &conf, mine, state, a).await,
        "adopt" => feed_adopt(&s, &conf).await,
        "reset" => s.replace_feeds(&conf, Map::new()).await.map_or_else(
            || fail("write", json!({})),
            |action| ok(json!({ "action": action })),
        ),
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
    let reply = json!({
        "reachable": true,
        "bytes": got,
        "truncated": got >= FEED_MAX_RAW,
    });
    let reply = with(with(reply, counts), json!({ "rc": 0 }));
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
    let cache = s.read_json(LOOKUPS).unwrap_or_default();
    let mut cache = cache.as_object().cloned().unwrap_or_default();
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

/// A connection's four addresses in a line of `/proc/net/nf_conntrack`:
/// the first `src=… dst=…`, and the last, the replies'.
fn conntrack_addrs(line: &str) -> Option<[&str; 4]> {
    let words: Vec<&str> = line.split_ascii_whitespace().collect();
    let mut pairs = words
        .array_windows()
        .filter_map(|[a, b]| Some((a.strip_prefix("src=")?, b.strip_prefix("dst=")?)));
    let (src, dst) = pairs.next()?;
    let (reply_src, reply_dst) = pairs.next_back()?;
    Some([src, dst, reply_src, reply_dst])
}

/// `([0-9]+) flow entries have been deleted`.
fn deleted_flows(out: &str) -> i64 {
    out.split_once(" flow entries have been deleted")
        .and_then(|(before, _)| before.rsplit(|c: char| !c.is_ascii_digit()).next())
        .and_then(|n| n.parse().ok())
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
        .root
        .read_lossy("/proc/net/nf_conntrack")
        .unwrap_or_default()
        .split('\n')
    {
        let of_it = |ip: &&str| lists::overlaps(lists::cidr(ip).as_ref(), Some(&n));
        if let Some(found) = conntrack_addrs(line).filter(|found| found.iter().any(of_it)) {
            let pair = (found[0].to_owned(), found[1].to_owned());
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
    let text = Zeroizing::new(s.root.read_lossy(MSMTPRC).unwrap_or_default());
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
    let old = Zeroizing::new(s.root.read_lossy(MSMTPRC).unwrap_or_default());
    let text = Zeroizing::new(mail::text(&old, &profile, &settings));
    if !s.write(MSMTPRC, &text, 0o600) {
        return fail("write", json!({}));
    }
    ok(json!({}))
}

pub(super) async fn mail_test<R: Runner + 'static>(s: Arc<Banip<R>>, _call: Call, (): ()) -> Value {
    let conf = Conf::load(&s.root, &["banip"]);
    if !s.root.is_executable(MSMTP) {
        return fail("no_msmtp", json!({}));
    }
    if !uc::truthy(Some(&conf.get("banip", "global", "ban_mailreceiver"))) {
        return fail("no_receiver", json!({}));
    }
    if !s.table_loaded().await {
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
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use milkflint_sys::{FakeRunner, Output, Root};

    use super::super::tests::{NOW, call, exe, put, read, router, seen, served};
    use super::*;
    use crate::tests::Doing;

    #[test]
    fn conntrack_parsing() {
        let line = "ipv4     2 tcp      6 431999 ESTABLISHED src=192.168.1.20 dst=192.0.2.7 sport=51234 dport=9000 src=192.0.2.7 dst=203.0.113.1 sport=9000 dport=51234 [ASSURED] mark=0 use=2";
        assert_eq!(
            conntrack_addrs(line),
            Some(["192.168.1.20", "192.0.2.7", "192.0.2.7", "203.0.113.1"])
        );
        let v6 = "ipv6    10 tcp      6 100 ESTABLISHED src=2001:db8::1 dst=2001:db8::2 sport=1 dport=2 src=2001:db8::2 dst=2001:db8::1 sport=2 dport=1";
        assert_eq!(
            conntrack_addrs(v6),
            Some(["2001:db8::1", "2001:db8::2", "2001:db8::2", "2001:db8::1"])
        );
        assert_eq!(conntrack_addrs("not conntrack"), None);
        assert_eq!(conntrack_addrs("src=192.0.2.1 dst=192.0.2.2 sport=1"), None);
        assert_eq!(
            deleted_flows("conntrack v1.4.8 (conntrack-tools): 3 flow entries have been deleted."),
            3
        );
        assert_eq!(deleted_flows("0 flow entries have been deleted"), 0);
        assert_eq!(deleted_flows("nothing"), 0);
    }

    const TABLE: &str = "/usr/sbin/nft -t list chain";
    const OWN: &str = r#"{ "url_4": "https://x.example/l", "rule": "feed 1", "descr": "mine" }"#;

    fn own() -> Value {
        ucjson::parse(OWN).unwrap()
    }

    fn feed_of(op: &str, name: &str) -> Value {
        json!({ "op": op, "name": name, "feed": own() })
    }

    /// A router with banIP on and its table loaded, `selected` its feeds.
    fn on(selected: &str) -> tempfile::TempDir {
        let dir = router();
        put(
            dir.path(),
            "/etc/config/banip",
            &format!("config banip 'global'\n\toption ban_enabled '1'\n{selected}"),
        );
        dir
    }

    #[tokio::test]
    async fn a_feed_of_ones_own_goes_in_banips_file_and_out_again() {
        let dir = on("\tlist ban_feed 'mine'\n");
        let d = dir.path();
        put(d, "/tmp/banIP-backup/banIP.mine.v4.gz", "old");
        put(d, "/tmp/banIP-backup/banIP.debl.v4.gz", "old");
        let runner = FakeRunner::new()
            .answer(TABLE, Output::ok(""))
            .answer("/sbin/uci batch", Output::ok(""))
            .answer(TABLE, Output::ok(""));
        let config = d.join("etc/config/banip");
        let saves = Doing::new(runner.clone()).on("/sbin/uci batch", move |_| {
            std::fs::write(&config, "config banip 'global'\n\toption ban_enabled '1'\n").unwrap();
        });
        let (_u, _s, client) = served(d, saves).await;
        let r = call(&client, "feed", feed_of("set", "mine")).await;
        assert_eq!(r, json!({ "ok": true, "action": "restart" }));
        let custom = ucjson::parse(&read(d, CUSTOM)).unwrap();
        assert_eq!(custom["mine"], own());
        assert_eq!(custom["debl"]["descr"], "debl", "banIP's own stay in it");
        assert_eq!(
            Root::at(d).list("/tmp/banIP-backup"),
            ["banIP.debl.v4.gz"],
            "the copy of the feed it replaces goes"
        );
        // removed: out of the file, out of the settings, and out of the
        // firewall at once, not only at the next update
        let r = call(&client, "feed", feed_of("remove", "mine")).await;
        assert_eq!(r, json!({ "ok": true, "action": "restart" }));
        assert_eq!(read(d, CUSTOM), "");
        let ran = seen(&runner);
        assert_eq!(
            ran.iter()
                .filter(|c| *c == "/usr/libexec/milkflint/banip-action restart")
                .count(),
            2
        );
        let batch = runner
            .seen()
            .iter()
            .map(Cmd::stdin_text)
            .collect::<String>();
        assert_eq!(batch, "delete banip.global.ban_feed\ncommit banip\n");
    }

    /// Not saved: the page is told, and what was there is still there, so
    /// the file doesn't count as edited by hand from then on.
    #[tokio::test]
    async fn a_feed_that_cannot_be_saved_leaves_what_was_there() {
        // a folder where each file should be
        for path in [CUSTOM, OWN_FEEDS] {
            let dir = router();
            let d = dir.path();
            std::fs::create_dir_all(d.join(&path[1..])).unwrap();
            let (_u, _s, client) = served(d, FakeRunner::new()).await;
            let r = call(&client, "feed", feed_of("set", "mine")).await;
            assert_eq!(r, json!({ "error": "write" }), "{path}");
            assert_eq!(read(d, CUSTOM), "");
            std::fs::remove_dir(d.join(&path[1..])).unwrap();
            let r = call(&client, "feed", feed_of("set", "mine")).await;
            assert_eq!(r, json!({ "ok": true, "action": null }), "{path}");
        }
        // the settings that name it aren't saved: it stays a feed
        let dir = on("\tlist ban_feed 'mine'\n");
        let (_u, _s, client) = served(dir.path(), FakeRunner::new()).await;
        let _: Value = call(&client, "feed", feed_of("set", "mine")).await;
        let before = read(dir.path(), CUSTOM);
        let r = call(&client, "feed", feed_of("remove", "mine")).await;
        assert_eq!(r, json!({ "error": "write" }));
        assert_eq!(read(dir.path(), CUSTOM), before);
    }

    #[tokio::test]
    async fn feeds_that_are_refused() {
        let dir = on("");
        let d = dir.path();
        let (_u, _s, client) = served(d, FakeRunner::new()).await;
        let feed = |args: Value| call(&client, "feed", args);
        let error = |why: &str| json!({ "error": why });
        assert_eq!(feed(json!({})).await, error("op"));
        assert_eq!(
            feed(json!({ "op": "set", "name": "x", "feed": own() })).await,
            json!({ "error": "invalid", "field": "name" })
        );
        for name in ["none", "a-name-far-too-long"] {
            assert_eq!(feed(feed_of("remove", name)).await, error("name"));
        }
        let import = |text: &str| feed(json!({ "op": "import", "text": text }));
        assert_eq!(feed(json!({ "op": "import" })).await, error("text"));
        for text in ["", "{}", "[1]", "{"] {
            assert_eq!(import(text).await, error("json"), "{text}");
        }
        assert_eq!(
            import(&json!({ "mine": own(), "other": { "descr": "no address" } }).to_string()).await,
            json!({ "error": "invalid", "name": "other", "field": "url" })
        );
        // the file edited by hand: only adopting it, or starting over, may
        // touch it
        let _: Value = feed(feed_of("set", "mine")).await;
        put(d, CUSTOM, "{ \"byhand\": {} }");
        for op in ["set", "remove", "import"] {
            assert_eq!(feed(feed_of(op, "mine")).await, error("edited"), "{op}");
        }
        assert_eq!(read(d, CUSTOM), "{ \"byhand\": {} }");
        put(d, CUSTOM, "not json");
        assert_eq!(feed(json!({ "op": "adopt" })).await, error("json"));
    }

    #[tokio::test]
    async fn feeds_imported_adopted_and_reset() {
        let dir = on("\tlist ban_feed 'second'\n");
        let d = dir.path();
        let runner = FakeRunner::new()
            .answer(TABLE, Output::ok(""))
            .answer("/sbin/uci batch", Output::ok(""));
        let (_u, _s, client) = served(d, runner.clone()).await;
        let feed = |args: Value| call(&client, "feed", args);
        let debl = json!({ "url_4": "https://a.b/c", "rule": "feed 1", "descr": "debl" });
        // banIP's own, unchanged, isn't one of yours
        let text = json!({ "mine": own(), "second": own(), "debl": debl }).to_string();
        assert_eq!(
            feed(json!({ "op": "import", "text": text })).await,
            json!({ "ok": true, "imported": ["mine", "second"], "action": "restart" })
        );
        assert!(seen(&runner).contains(&"/usr/libexec/milkflint/banip-action restart".to_owned()));

        // edited by hand: what's right in it is taken over
        let by_hand = json!({ "debl": debl, "byhand": own(), "wrong": {} }).to_string();
        put(d, CUSTOM, &by_hand);
        assert_eq!(
            feed(json!({ "op": "adopt" })).await,
            json!({ "ok": true, "own": ["byhand"], "action": null })
        );
        let custom = ucjson::parse(&read(d, CUSTOM)).unwrap();
        assert_eq!(custom, json!({ "debl": debl, "byhand": own() }));

        assert_eq!(
            feed(json!({ "op": "reset" })).await,
            json!({ "ok": true, "action": null })
        );
        assert_eq!(read(d, CUSTOM), "", "banIP's own list again");
        assert_eq!(
            ucjson::parse(&read(d, OWN_FEEDS)).unwrap(),
            json!({ "feeds": {}, "hash": null })
        );
    }

    #[tokio::test]
    async fn imported_adopted_or_reset_feeds_that_cannot_be_saved() {
        let dir = router();
        let d = dir.path();
        let (_u, _s, client) = served(d, FakeRunner::new()).await;
        put(d, CUSTOM, &json!({ "byhand": own() }).to_string());
        crate::tests::full_flash(&Root::at(d), OWN_FEEDS);
        let text = json!({ "mine": own() }).to_string();
        for op in ["adopt", "reset"] {
            assert_eq!(
                call(&client, "feed", json!({ "op": op })).await,
                json!({ "error": "write" }),
                "{op}"
            );
            assert_eq!(
                ucjson::parse(&read(d, CUSTOM)).unwrap(),
                json!({ "byhand": own() })
            );
        }
        std::fs::remove_file(d.join(&CUSTOM[1..])).unwrap();
        assert_eq!(
            call(&client, "feed", json!({ "op": "import", "text": text })).await,
            json!({ "error": "write" })
        );
        assert_eq!(read(d, CUSTOM), "");
    }

    #[tokio::test]
    async fn a_feed_tried_out() {
        const URL: &str = "https://x.example/l";
        let fetch = format!("/bin/uclient-fetch -q --timeout=15 -O - {URL}");
        let list = "# a list\n192.0.2.1\n2001:db8::/32\nnone\n";
        let runner = FakeRunner::new()
            .answer(&fetch, Output::ok(list))
            .answer(&fetch, Output::ok("packed"))
            .answer("/bin/gunzip -c", Output::ok(list))
            .answer(&fetch, Output::ok("packed"))
            .answer(&fetch, Output::failed(8, "HTTP error 404\n"))
            .answer(&fetch, Output::failed(8, ""));
        let dir = router();
        let (_u, _s, client) = served(dir.path(), runner.clone()).await;
        let test = |flag: &str| {
            let args = json!({ "url": URL, "rule": "feed 1", "flag": flag });
            call(&client, "feed_test", args)
        };
        let found = |bytes: usize, v4: u8, v6: u8, sample: Value| {
            json!({ "ok": true, "reachable": true, "bytes": bytes, "truncated": false,
                    "v4": v4, "v6": v6, "sample": sample, "rc": 0 })
        };
        let sample = json!(["192.0.2.1", "2001:db8::/32"]);
        assert_eq!(test("").await, found(list.len(), 1, 1, sample.clone()));
        assert_eq!(test("gz").await, found(6, 1, 1, sample));
        assert_eq!(runner.seen()[2].stdin_text(), "packed");
        // not packed after all, or no gunzip
        assert_eq!(test("gz tcp").await, found(6, 0, 0, json!([])));
        // nothing got: what the program said, or nothing at all, or no program
        for why in ["HTTP error 404", "empty", "empty"] {
            assert_eq!(
                test("").await,
                json!({ "ok": true, "reachable": false, "error": why, "bytes": 0 })
            );
        }
        assert_eq!(
            call(&client, "feed_test", json!({ "url": URL, "rule": "x" })).await,
            json!({ "error": "invalid", "field": "rule" })
        );
    }

    #[tokio::test]
    async fn an_addresss_registry_record() {
        let dir = router();
        let d = dir.path();
        let kept = json!({
            "192.0.2.1": { "at": NOW - 60, "address": "192.0.2.1", "name": "kept" },
            "192.0.2.2": { "at": NOW - 90_000, "address": "192.0.2.2", "name": "old" },
        });
        put(d, LOOKUPS, &kept.to_string());
        let rdap = |ip: &str| {
            format!("/bin/uclient-fetch -q --timeout=10 -O - https://rdap.db.ripe.net/ip/{ip}")
        };
        let runner = FakeRunner::new()
            .answer(
                &rdap("192.0.2.2"),
                Output::ok(r#"{ "name": "NEW", "country": "NL" }"#),
            )
            .answer(&rdap("192.0.2.3"), Output::ok("<html>"));
        let (_u, _s, client) = served(d, runner.clone()).await;
        let lookup = |ip: &str| call(&client, "lookup", json!({ "address": ip }));
        assert_eq!(lookup("192.0.2.1").await["name"], "kept");
        assert_eq!(seen(&runner), Vec::<String>::new());
        let r = lookup("192.0.2.2").await;
        assert_eq!(
            (&r["ok"], &r["name"], &r["country"], &r["at"]),
            (&json!(true), &json!("NEW"), &json!("NL"), &json!(NOW))
        );
        let now = ucjson::parse(&read(d, LOOKUPS)).unwrap();
        assert_eq!(now["192.0.2.2"]["name"], "NEW");
        assert_eq!(lookup("192.0.2.3").await, json!({ "error": "lookup" }));
        for bad in ["192.0.2.0/24", "x.example", ""] {
            assert_eq!(lookup(bad).await, json!({ "error": "address" }), "{bad}");
        }
    }

    #[tokio::test]
    async fn open_connections_of_an_address_ended() {
        let dir = router();
        let d = dir.path();
        let flow = |a: &str, b: &str, c: &str| {
            format!(
                "ipv4 2 tcp 6 100 ESTABLISHED src={a} dst={b} sport=1 dport=2 src={b} dst={c} sport=2 dport=1 use=2"
            )
        };
        let table = [
            flow("192.168.1.20", "192.0.2.7", "203.0.113.1"),
            // the same two again, on other ports
            flow("192.168.1.20", "192.0.2.7", "203.0.113.1"),
            flow("192.168.1.21", "192.0.2.9", "203.0.113.1"),
            flow("192.168.1.22", "198.51.100.1", "203.0.113.1"),
            "ipv4 2 unknown".to_owned(),
        ];
        put(d, "/proc/net/nf_conntrack", &table.join("\n"));
        let runner = FakeRunner::new().answer(
            "/usr/sbin/conntrack -D -s 192.168.1.20 -d 192.0.2.7",
            Output::ok("conntrack v1.4.8 (conntrack-tools): 2 flow entries have been deleted.\n"),
        );
        let (_u, _s, client) = served(d, runner.clone()).await;
        let flush = |to: &str| call(&client, "flush", json!({ "address": to }));
        assert_eq!(
            flush("192.0.2.0/24").await,
            json!({ "error": "no_conntrack" })
        );
        exe(d, CONNTRACK);
        // one of the two couldn't be: only what was ended is counted
        assert_eq!(
            flush("192.0.2.0/24").await,
            json!({ "ok": true, "ended": 2, "pairs": 2 })
        );
        assert_eq!(
            seen(&runner),
            [
                "/usr/sbin/conntrack -D -s 192.168.1.20 -d 192.0.2.7",
                "/usr/sbin/conntrack -D -s 192.168.1.21 -d 192.0.2.9",
            ]
        );
        assert_eq!(flush("x").await, json!({ "error": "address" }));
        let r = call(&client, "flush", json!({})).await;
        assert_eq!(r, json!({ "error": "address" }));
    }

    #[tokio::test]
    async fn one_install_at_a_time() {
        let dir = router();
        let d = dir.path();
        let runner = FakeRunner::new();
        let (_u, _s, client) = served(d, runner.clone()).await;
        let install = |pkg: &str| call(&client, "install", json!({ "package": pkg }));
        assert_eq!(install("nmap").await, json!({ "error": "package" }));
        let busy = |since: u64| json!({ "busy": true, "started": NOW - since }).to_string();
        put(d, INSTALL, &busy(599));
        assert_eq!(install("msmtp").await, json!({ "error": "busy" }));
        // one that never said it was done
        put(d, INSTALL, &busy(600));
        assert_eq!(install("msmtp").await, json!({ "ok": true }));
        put(d, INSTALL, r#"{ "busy": false }"#);
        assert_eq!(install("conntrack").await, json!({ "ok": true }));
        assert_eq!(
            seen(&runner),
            [
                "/usr/libexec/milkflint/banip-install msmtp",
                "/usr/libexec/milkflint/banip-install conntrack",
            ]
        );
    }

    #[tokio::test]
    async fn a_mail_tried_out() {
        let dir = on("");
        let d = dir.path();
        let runner = FakeRunner::new().answer(TABLE, Output::ok(""));
        let (_u, _s, client) = served(d, runner.clone()).await;
        let test = || call(&client, "mail_test", json!({}));
        assert_eq!(test().await, json!({ "error": "no_msmtp" }));
        exe(d, MSMTP);
        assert_eq!(test().await, json!({ "error": "no_receiver" }));
        put(
            d,
            "/etc/config/banip",
            "config banip 'global'\n\toption ban_mailreceiver 'me@example.org'\n",
        );
        assert_eq!(test().await, json!({ "ok": true }));
        assert_eq!(
            seen(&runner).last().map(String::as_str),
            Some("/etc/init.d/banip report mail")
        );
        // its rules aren't there: nothing to report on
        assert_eq!(test().await, json!({ "error": "off" }));

        std::fs::create_dir_all(d.join(&MSMTPRC[1..])).unwrap();
        let args = json!({ "host": "smtp.example.org", "port": 587, "tls": "starttls",
                           "user": "me", "password": "pw", "from": "me@example.org" });
        assert_eq!(
            call(&client, "mail_set", args).await,
            json!({ "error": "write" })
        );
    }

    /// What `banip-sync custom` does after an update of banIP: its new
    /// catalogue with your feeds, unless the file was edited by hand.
    #[test]
    fn banips_new_catalogue_with_your_feeds() {
        let dir = router();
        let d = dir.path();
        let banip = Banip::new(milkflint_sys::Host::new(
            Root::at(d),
            FakeRunner::new(),
            milkflint_sys::FakeClock::new(NOW),
        ));
        let mut mine = Map::new();
        drop(mine.insert("mine".into(), own()));
        assert!(banip.save_feeds(mine));
        put(
            d,
            super::super::FEEDS,
            r#"{ "newer": { "descr": "newer" } }"#,
        );
        banip.sync_custom();
        let custom = ucjson::parse(&read(d, CUSTOM)).unwrap();
        assert_eq!(
            custom,
            json!({ "newer": { "descr": "newer" }, "mine": own() })
        );
        let before = read(d, CUSTOM);
        crate::tests::full_flash(&Root::at(d), CUSTOM);
        put(d, super::super::FEEDS, "{}");
        banip.sync_custom();
        assert_eq!(read(d, CUSTOM), before, "a full flash leaves the old one");
    }

    /// Still in banIP's file: it stays in its settings too, and isn't said
    /// to be gone.
    #[tokio::test]
    async fn a_feed_that_stays_in_the_file_is_not_said_to_be_gone() {
        let dir = on("\tlist ban_feed 'mine'\n");
        let d = dir.path();
        let runner = FakeRunner::new().answer("/sbin/uci batch", Output::ok(""));
        let (_u, _s, client) = served(d, runner.clone()).await;
        let set = json!({ "op": "set", "name": "mine", "feed": own() });
        assert_eq!(call(&client, "feed", set).await["ok"], true);
        let before = read(d, OWN_FEEDS);
        crate::tests::full_flash(&Root::at(d), CUSTOM);
        let gone = json!({ "op": "remove", "name": "mine" });
        assert_eq!(
            call(&client, "feed", gone).await,
            json!({ "error": "write" })
        );
        assert_eq!(read(d, OWN_FEEDS), before);
        assert!(!seen(&runner).contains(&"/sbin/uci batch".to_owned()));
    }

    /// A feed that goes with the file edited by hand, or with all of the
    /// page's own, leaves as one removed does.
    #[tokio::test]
    async fn feeds_gone_with_an_adopted_or_reset_file_leave_the_firewall() {
        let selected = "\tlist ban_feed 'debl'\n\tlist ban_feed 'mine'\n\
             \tlist ban_feed 'unknown'\n\tlist ban_feedin 'mine'\n";
        for op in ["adopt", "reset"] {
            let dir = on(selected);
            let d = dir.path();
            let runner = FakeRunner::new()
                .answer("/sbin/uci batch", Output::ok(""))
                .answer(TABLE, Output::ok(""));
            let (_u, _s, client) = served(d, runner.clone()).await;
            put(
                d,
                OWN_FEEDS,
                &json!({ "feeds": { "mine": own() }, "hash": "" }).to_string(),
            );
            put(d, CUSTOM, &json!({ "byhand": own() }).to_string());
            put(d, "/tmp/banIP-backup/banIP.mine.v4.gz", "old");
            let r = call(&client, "feed", json!({ "op": op })).await;
            assert_eq!(r["action"], "restart", "{op}: {r}");
            let batch: String = runner.seen().iter().map(Cmd::stdin_text).collect();
            assert_eq!(
                batch,
                "set banip.global.ban_feed='debl'\nadd_list banip.global.ban_feed='unknown'\n\
                 delete banip.global.ban_feedin\ncommit banip\n"
            );
            assert_eq!(Root::at(d).list("/tmp/banIP-backup"), Vec::<String>::new());
        }
    }

    /// banIP starts again only for a feed in use that isn't as it was.
    #[tokio::test]
    async fn adopting_what_is_in_use_already_leaves_banip_alone() {
        let dir = on("\tlist ban_feed 'debl'\n\tlist ban_feed 'mine'\n");
        let d = dir.path();
        let runner = FakeRunner::new().answer(TABLE, Output::ok(""));
        let (_u, _s, client) = served(d, runner.clone()).await;
        let other = json!({ "url_4": "https://a.b/other", "rule": "feed 1", "descr": "debl" });
        put(
            d,
            CUSTOM,
            &json!({ "debl": other, "mine": own() }).to_string(),
        );
        assert_eq!(
            call(&client, "feed", json!({ "op": "adopt" })).await,
            json!({ "ok": true, "own": ["debl", "mine"], "action": null })
        );
        assert_eq!(seen(&runner), Vec::<String>::new());
        // one of banIP's own that is as banIP has it again
        put(
            d,
            "/etc/config/banip",
            &read(d, "/etc/config/banip").replace("mine", "unknown"),
        );
        assert_eq!(
            call(&client, "feed", json!({ "op": "reset" })).await,
            json!({ "ok": true, "action": "restart" })
        );
        assert!(!seen(&runner).contains(&"/sbin/uci batch".to_owned()));
    }

    /// The settings can't be saved: the files are as they were, a hand's
    /// spacing and all.
    #[tokio::test]
    async fn feeds_whose_settings_cannot_be_saved_stay_as_they_were() {
        let by_hand = json!({ "wrong": {}, "byhand": own() }).to_string();
        for op in ["adopt", "reset"] {
            let dir = on("\tlist ban_feed 'wrong'\n");
            let d = dir.path();
            let (_u, _s, client) = served(d, FakeRunner::new()).await;
            put(d, CUSTOM, &by_hand);
            let r = call(&client, "feed", json!({ "op": op })).await;
            assert_eq!(r, json!({ "error": "write" }), "{op}");
            assert_eq!(read(d, CUSTOM), by_hand);
            assert!(!d.join(&OWN_FEEDS[1..]).exists());
        }
    }

    /// The lookups' file broken: asked again, and it's whole after.
    #[tokio::test]
    async fn a_broken_file_of_lookups() {
        let dir = on("debl");
        put(dir.path(), LOOKUPS, "[ 5 ]");
        let answer =
            r#"{ "name": "EXAMPLE", "startAddress": "192.0.2.0", "endAddress": "192.0.2.255" }"#;
        let runner = FakeRunner::new().answer(UCLIENT_FETCH, Output::ok(answer));
        let (_u, _s, client) = served(dir.path(), runner).await;
        let r = call(&client, "lookup", json!({ "address": "192.0.2.7" })).await;
        assert_eq!(r["name"], "EXAMPLE", "{r}");
        assert!(read(dir.path(), LOOKUPS).starts_with("{ \"192.0.2.7\": {"));
    }
}
