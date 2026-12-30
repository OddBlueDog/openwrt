//! Its settings file: the first one, what the chain needs of it, and its
//! users.

use milkflint_core::{uc, ucjson};
use serde_json::{Value, json};

use super::{API_USER, DNSMASQ, SESSION_TTL_OWN, SESSION_TTL_ROUTER, uc_length};
use crate::adguardhome::yaml::{self, Node, Repl};

// ---- the first settings ----------------------------------------------------------

/// `"text"` with `\` and `"` escaped.
pub fn yq(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// AdGuard Home's settings as MilkFlint first writes them (`yaml_config`):
/// `user` and `hash` are `None` with the router login.
pub fn yaml_config(
    user: Option<&str>,
    hash: Option<&str>,
    api_hash: &str,
    address: &str,
) -> String {
    let ttl = if user.is_some() {
        SESSION_TTL_OWN
    } else {
        SESSION_TTL_ROUTER
    };
    let mut lines = vec![
        "# MilkFlint wrote these first settings (its AdGuard Home page). AdGuard Home".to_owned(),
        "# rewrites this file: change its settings in its own web interface.".to_owned(),
        "http:".to_owned(),
        format!("  address: {address}"),
        format!("  session_ttl: {ttl}"),
        "users:".to_owned(),
    ];
    if let (Some(u), Some(h)) = (user, hash) {
        lines.push(format!("  - name: {}", yq(u)));
        lines.push(format!("    password: {}", yq(h)));
    }
    lines.push(format!("  - name: {}", yq(API_USER)));
    lines.push(format!("    password: {}", yq(api_hash)));
    let rest = [
        "auth_attempts: 5",
        "block_auth_min: 15",
        "theme: auto",
        "dns:",
        "  bind_hosts:",
        "    - 0.0.0.0",
        "  port: 3053",
        "  anonymize_client_ip: false",
        "  ratelimit: 300",
        "  ratelimit_subnet_len_ipv4: 32",
        "  ratelimit_subnet_len_ipv6: 128",
        "  ratelimit_whitelist:",
        "    - 127.0.0.1",
        "    - ::1",
        "  refuse_any: true",
        "  upstream_dns:",
        "    - 127.0.0.1:53",
        "  upstream_dns_file: \"\"",
        "  bootstrap_dns:",
        "    - 127.0.0.1:53",
        "  fallback_dns: []",
        "  upstream_mode: load_balance",
        "  cache_enabled: true",
        "  cache_size: 4194304",
        "  cache_optimistic: false",
        "  enable_dnssec: false",
        "  edns_client_subnet:",
        "    custom_ip: \"\"",
        "    enabled: false",
        "    use_custom: false",
        "  handle_ddr: false",
        "  use_private_ptr_resolvers: true",
        "  local_ptr_upstreams:",
        "    - 127.0.0.1:53",
        "  use_dns64: false",
        "  serve_http3: false",
        "  use_http3_upstreams: false",
        "  serve_plain_dns: true",
        "  hostsfile_enabled: false",
        "tls:",
        "  enabled: false",
        "  port_https: 0",
        "  port_dns_over_tls: 0",
        "  port_dns_over_quic: 0",
        "querylog:",
        "  dir_path: /tmp/adguardhome",
        "  interval: 24h",
        "  size_memory: 1000",
        "  enabled: true",
        "  file_enabled: true",
        "statistics:",
        "  interval: 24h",
        "  enabled: true",
        "filters: []",
        "whitelist_filters: []",
        "user_rules: []",
        "dhcp:",
        "  enabled: false",
        "filtering:",
        "  protection_enabled: true",
        "  filtering_enabled: true",
        "  filters_update_interval: 24",
        "clients:",
        "  runtime_sources:",
        "    whois: false",
        "    arp: true",
        "    rdns: true",
        "    dhcp: false",
        "    hosts: true",
        "  persistent: []",
        "log:",
        "  enabled: true",
        "  verbose: false",
        "schema_version: 34",
        "",
    ];
    lines.extend(rest.iter().map(|l| (*l).to_owned()));
    lines.join("\n")
}

// ---- what the chain needs from its settings ---------------------------------------

/// One setting not as the chain needs it (`check_settings`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// Its dotted key (`file`, `users`, `users.api` for the special ones).
    pub key: &'static str,
    /// What the file has.
    pub have: Value,
    /// What to put back (raw values), `Null` for none.
    pub want: Value,
    /// Whether lookups or the router suffer (else it's a note).
    pub breaks: bool,
    /// Why, for the page.
    pub what: String,
}

impl Issue {
    /// As the page gets it.
    pub fn to_json(&self) -> Value {
        json!({
            "key": self.key,
            "have": self.have,
            "want": self.want,
            "breaks": self.breaks,
            "what": self.what,
        })
    }
}

fn same_json(a: &Value, b: &Value) -> bool {
    ucjson::to_string(a) == ucjson::to_string(b)
}

fn is_text(v: &Value, text: &str) -> bool {
    v.as_str() == Some(text)
}

/// `map(users ?? [], (u) => u?.name)`: `None` when `users` isn't a list
/// (ucode's `map` gives `null` then).
fn user_names(tree: Option<&Node>) -> Option<Vec<Value>> {
    match yaml::value(tree, "users") {
        Value::Null => Some(Vec::new()),
        Value::Array(items) => Some(
            items
                .iter()
                .map(|u| uc::prop(Some(u), "name").cloned().unwrap_or(Value::Null))
                .collect(),
        ),
        _ => None,
    }
}

/// The users the page shows (all but MilkFlint's own account).
pub fn page_users(tree: Option<&Node>) -> Vec<Value> {
    user_names(tree)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| !n.is_null() && !is_text(n, API_USER))
        .collect()
}

/// The chain's settings that aren't as MilkFlint needs them. `address`: its
/// web interface's (LAN:3000); `router_login`: whether MilkFlint's router
/// login signs in to it.
pub fn check_settings(tree: Option<&Node>, address: &str, router_login: bool) -> Vec<Issue> {
    let Some(t) = tree else {
        return vec![issue(
            "file",
            Value::Null,
            Value::Null,
            true,
            "AdGuard Home\u{2019}s settings file is missing or unreadable.".to_owned(),
        )];
    };
    let mut out = Vec::new();
    where_issues(t, address, &mut out);
    upstream_issues(t, &mut out);
    user_issues(t, router_login, &mut out);
    out
}

const fn issue(key: &'static str, have: Value, want: Value, breaks: bool, what: String) -> Issue {
    Issue {
        key,
        have,
        want,
        breaks,
        what,
    }
}

/// `${v ?? none}`.
fn text_or(v: &Value, none: &str) -> String {
    if v.is_null() {
        none.to_owned()
    } else {
        uc::template(Some(v))
    }
}

/// Where it answers: its DNS port and addresses, its web interface, its
/// DHCP server.
fn where_issues(t: &Node, address: &str, out: &mut Vec<Issue>) {
    let tree = Some(t);
    let port = yaml::value(tree, "dns.port");
    if !is_text(&port, "3053") {
        let what = format!(
            "Its DNS port is {}, not 3053: your devices\u{2019} lookups don\u{2019}t reach it.",
            text_or(&port, "not set")
        );
        out.push(issue("dns.port", port, json!("3053"), true, what));
    }
    let binds = yaml::value(tree, "dns.bind_hosts");
    if !same_json(&binds, &json!(["0.0.0.0"])) {
        out.push(issue(
            "dns.bind_hosts",
            binds,
            json!(["0.0.0.0"]),
            true,
            "It listens for DNS on chosen addresses only: lookups from some of your networks don\u{2019}t reach it.".to_owned(),
        ));
    }
    let web = yaml::value(tree, "http.address");
    if !is_text(&web, address) {
        let what = format!(
            "Its web interface is at {}, not {address}: it should be on the home network\u{2019}s address only.",
            text_or(&web, "no address")
        );
        out.push(issue("http.address", web, json!(address), true, what));
    }
    if is_text(&yaml::value(tree, "dhcp.enabled"), "true") {
        out.push(issue(
            "dhcp.enabled",
            json!("true"),
            json!("false"),
            true,
            "Its DHCP server is on: the router already gives your devices their addresses, and two DHCP servers hand out clashing ones.".to_owned(),
        ));
    }
}

/// What it asks: dnsmasq only, for everything; its HTTPS server and cache.
fn upstream_issues(t: &Node, out: &mut Vec<Issue>) {
    let tree = Some(t);
    let dnsmasq = json!([DNSMASQ]);
    let ups = yaml::value(tree, "dns.upstream_dns");
    let ups_file = yaml::value(tree, "dns.upstream_dns_file");
    if !same_json(&ups, &dnsmasq) || (!ups_file.is_null() && !is_text(&ups_file, "")) {
        out.push(issue(
            "dns.upstream_dns",
            ups,
            dnsmasq.clone(),
            true,
            "Its upstream DNS servers were changed: lookups skip the DNS page\u{2019}s servers, the names on your network and rebinding protection.".to_owned(),
        ));
    }
    let boot = yaml::value(tree, "dns.bootstrap_dns");
    let fall = yaml::value(tree, "dns.fallback_dns");
    let fall_len = if fall.is_null() {
        Some(0)
    } else {
        uc_length(Some(&fall))
    };
    if !same_json(&boot, &dnsmasq) || fall_len.is_some_and(|n| n > 0) {
        out.push(issue(
            "dns.bootstrap_dns",
            json!({ "bootstrap": boot, "fallback": fall }),
            dnsmasq.clone(),
            true,
            "Its bootstrap or fallback DNS servers were changed: some lookups go out past the DNS page\u{2019}s servers.".to_owned(),
        ));
    }
    let ptr = yaml::value(tree, "dns.local_ptr_upstreams");
    if !same_json(&ptr, &dnsmasq)
        || !is_text(&yaml::value(tree, "dns.use_private_ptr_resolvers"), "true")
    {
        out.push(issue(
            "dns.local_ptr_upstreams",
            ptr,
            dnsmasq,
            false,
            "Its private reverse DNS servers were changed: it may not show your devices\u{2019} names.".to_owned(),
        ));
    }
    if is_text(&yaml::value(tree, "tls.enabled"), "true") {
        let https = yaml::value(tree, "tls.port_https");
        if let Some(p @ ("443" | "80")) = https.as_str() {
            let what = format!(
                "Its HTTPS server uses port {p}, the router\u{2019}s own web interface\u{2019}s."
            );
            out.push(issue(
                "tls.port_https",
                https.clone(),
                json!("0"),
                true,
                what,
            ));
        }
    }
    if is_text(&yaml::value(tree, "dns.cache_enabled"), "false") {
        out.push(issue(
            "dns.cache_enabled",
            json!("false"),
            json!("true"),
            false,
            "Its own cache is off: every lookup it lets through waits for the router\u{2019}s DNS, even one it answered a moment ago.".to_owned(),
        ));
    }
}

/// Its accounts: MilkFlint's own, and (without the router login) one of
/// the household's.
fn user_issues(t: &Node, router_login: bool, out: &mut Vec<Issue>) {
    let users = user_names(Some(t));
    let has_api = users
        .as_ref()
        .is_some_and(|u| u.iter().any(|n| is_text(n, API_USER)));
    if router_login {
        if !has_api {
            out.push(issue(
                "users.api",
                Value::Null,
                Value::Null,
                true,
                "MilkFlint\u{2019}s own account in it is gone: anyone on your network can open it, and this page can\u{2019}t sign you in or show its figures.".to_owned(),
            ));
        }
        return;
    }
    if !has_api {
        out.push(issue(
            "users.api",
            Value::Null,
            Value::Null,
            false,
            "MilkFlint\u{2019}s own account in it is gone: this page can\u{2019}t show its figures.".to_owned(),
        ));
    }
    let has_own = users
        .as_ref()
        .is_some_and(|u| u.iter().any(|n| !is_text(n, API_USER)));
    if !has_own {
        out.push(issue(
            "users",
            Value::Null,
            Value::Null,
            true,
            "It has no account of yours: anyone on your network can open it. Set a user name and password below.".to_owned(),
        ));
    }
}

/// `want` as [`yaml::set`] takes it.
fn repl_of(want: &Value) -> Repl {
    match want {
        Value::Array(items) => Repl::List(items.iter().map(|v| uc::template(Some(v))).collect()),
        other => Repl::Raw(uc::template(Some(other))),
    }
}

/// The users' block: each account but `name` that has a name and a
/// password, then `name` with `hash` (`add_user`). Returns `None` if `users`
/// cannot be safely inserted into a partially parsed file.
pub fn add_user(text: &str, name: &str, hash: &str) -> Option<String> {
    let tree = yaml::parse(text);
    let mut block = vec!["users:".to_owned()];
    // `for (let u in users)`: a list's items, an object's keys (text: no name)
    if let Value::Array(users) = yaml::value(tree.as_ref(), "users") {
        for u in &users {
            let n = uc::prop(Some(u), "name").filter(|v| !v.is_null());
            let p = uc::prop(Some(u), "password").filter(|v| !v.is_null());
            if let (Some(n), Some(p)) = (n, p)
                && !is_text(n, name)
            {
                block.push(format!("  - name: {}", yq(&uc::template(Some(n)))));
                block.push(format!("    password: {}", yq(&uc::template(Some(p)))));
            }
        }
    }
    block.push(format!("  - name: {}", yq(name)));
    block.push(format!("    password: {}", yq(hash)));
    yaml::replace_users(text, tree.as_ref(), block)
}

/// The settings with each of `fixes` put back; `users.api` with `api_hash`
/// (`users` can't be: the page asks for a password).
pub fn repair_settings(text: &str, fixes: &[Issue], api_hash: Option<&str>) -> String {
    let mut text = text.to_owned();
    for f in fixes {
        if f.want.is_null() && f.key != "users.api" {
            continue;
        }
        let t = match f.key {
            "dns.upstream_dns" => yaml::set(&text, f.key, &repl_of(&f.want)).and_then(|t| {
                yaml::set(&t, "dns.upstream_dns_file", &Repl::Raw("\"\"".to_owned()))
            }),
            "dns.bootstrap_dns" => yaml::set(&text, f.key, &repl_of(&f.want))
                .and_then(|t| yaml::set(&t, "dns.fallback_dns", &Repl::List(Vec::new()))),
            "dns.local_ptr_upstreams" => yaml::set(&text, f.key, &repl_of(&f.want)).and_then(|t| {
                yaml::set(
                    &t,
                    "dns.use_private_ptr_resolvers",
                    &Repl::Raw("true".to_owned()),
                )
            }),
            "users.api" => api_hash.and_then(|h| add_user(&text, API_USER, h)),
            key => yaml::set(&text, key, &repl_of(&f.want)),
        };
        if let Some(t) = t.filter(|t| !t.is_empty()) {
            text = t;
        }
    }
    text
}

/// The settings with the users replaced: `user` with `hash` (none with the
/// router login) and MilkFlint's own account, and the sessions' life to
/// match (`set_users`).
///
/// `None` as [`yaml::replace_users`] gives it.
pub fn set_users(
    text: &str,
    user: Option<&str>,
    hash: Option<&str>,
    api_hash: &str,
) -> Option<String> {
    let tree = yaml::parse(text);
    let mut block = vec!["users:".to_owned()];
    if let (Some(u), Some(h)) = (user, hash) {
        block.push(format!("  - name: {}", yq(u)));
        block.push(format!("    password: {}", yq(h)));
    }
    block.push(format!("  - name: {}", yq(API_USER)));
    block.push(format!("    password: {}", yq(api_hash)));
    let next = yaml::replace_users(text, tree.as_ref(), block)?;
    let ttl = if user.is_some() {
        SESSION_TTL_OWN
    } else {
        SESSION_TTL_ROUTER
    };
    Some(yaml::set(&next, "http.session_ttl", &Repl::Raw(ttl.to_owned())).unwrap_or(next))
}
