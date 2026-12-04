//! AdGuard Home's pure logic, as the ucode had it.
//!
//! From `adguardhome.uc`, `rpcd.uc` and `adguardhome-monitor`: the settings
//! MilkFlint writes and the ones
//! the DNS chain needs ([`check_settings`], [`repair_settings`]), its
//! figures shaped for the page, which interfaces the redirect covers (fw4's
//! own reading of the zones and rules), the redirect's nftables table, the
//! devices sent through the VPN and Device control's `SafeSearch` people, and
//! the health check's DNS packet and the API's HTTP replies. No I/O.

use std::fmt::Write as _;

use indexmap::IndexMap;
use milkflint_core::uc::{self, Num};
use milkflint_core::ucjson;
use milkflint_sys::uci::{Package, Section, UciValue};
use milkflint_sys::vpn;
use serde_json::{Map, Number, Value, json};

use super::yaml::{self, Node, Repl};

/// AdGuard Home's settings.
pub const CONFIG: &str = "/etc/adguardhome/AdGuardHome.yaml";
/// MilkFlint's own account's password (root only).
pub const KEY: &str = "/etc/milkflint/adguardhome.key";
/// The monitor's state, for the page and the Dashboard.
pub const STATE: &str = "/var/run/milkflint/adguardhome.json";
/// MilkFlint's account's session cookie.
pub const COOKIE: &str = "/var/run/milkflint/adguardhome.cookie";
/// Written (a time) while the page or the package updater changes it.
pub const PAUSE: &str = "/var/run/milkflint/adguardhome.pause";
/// The one-time sign-in tokens for `/cgi-bin/milkflint-adguardhome`.
pub const OPEN_DIR: &str = "/var/run/milkflint/agh-open";
/// A token's life.
pub const OPEN_TTL_S: i64 = 30;
/// Its web sessions' life with MilkFlint's router login.
pub const SESSION_TTL_ROUTER: &str = "1h";
/// ... with a password of its own.
pub const SESSION_TTL_OWN: &str = "720h";
/// Its program.
pub const BIN: &str = "/usr/bin/AdGuardHome";
/// Its service.
pub const AGH_INIT: &str = "/etc/init.d/adguardhome";
/// The monitor's service.
pub const MONITOR_INIT: &str = "/etc/init.d/milkflint-adguardhome";
/// Where it answers DNS.
pub const DNS_PORT: u16 = 3053;
/// Its web interface's port.
pub const WEB_PORT: u16 = 3000;
/// dnsmasq, which it asks for everything.
pub const DNSMASQ: &str = "127.0.0.1:53";
/// MilkFlint's own account in it.
pub const API_USER: &str = "milkflint";
/// Its query log, in RAM.
pub const QUERYLOG_DIR: &str = "/tmp/adguardhome";
/// Lookups a second from one address, at most.
pub const RATELIMIT: u32 = 300;
/// Where the page finds its licence.
pub const LICENSES: &str = "/licenses/adguardhome/";
/// The redirect's table.
pub const TABLE: &str = "milkflint_adguardhome";
/// The VPN devices' own dnsproxy (one tunnel's: [`served`]).
pub const VPN_PORT: u16 = 5454;
/// MilkFlint's clients in it: `wg_out`'s (another tunnel's has its name
/// in it, [`vpn_client_name`]).
pub const VPN_CLIENT: &str = "Through the VPN (MilkFlint)";
/// The devices excepted from "every device".
pub const NOVPN_CLIENT: &str = "Not through the VPN (MilkFlint)";
/// The router's own checks.
pub const ROUTER_CLIENT: &str = "This router (MilkFlint)";
/// Device control's people with `SafeSearch` on.
pub const DEVCTL_PREFIX: &str = "Device control: ";
/// The letters of a token.
const ABC: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

// ---- ucode's ways ------------------------------------------------------------

/// `a ?? b` for a property read off a JSON value.
fn or_null(v: Option<&Value>) -> Option<&Value> {
    v.filter(|x| !x.is_null())
}

fn num_value(n: Num) -> Value {
    n.to_json().unwrap_or(Value::Null)
}

/// ucode's `a + b`: text if either is text, else a number (`null` where
/// ucode's would be NaN, which JSON can't hold).
pub fn uc_add(a: &Value, b: &Value) -> Value {
    if a.is_string() || b.is_string() {
        return Value::String(format!(
            "{}{}",
            uc::template(Some(a)),
            uc::template(Some(b))
        ));
    }
    let wide = |n: Num| match n {
        Num::Int(i) => Some(i128::from(i)),
        Num::UInt(u) => Some(i128::from(u)),
        Num::Double(_) | Num::NaN => None,
    };
    let (x, y) = (uc::plus(Some(a)), uc::plus(Some(b)));
    if matches!(x, Num::NaN) || matches!(y, Num::NaN) {
        return Value::Null;
    }
    if let (Some(p), Some(q)) = (wide(x), wide(y))
        && let Some(sum) = p.checked_add(q)
    {
        if let Ok(i) = i64::try_from(sum) {
            return Value::from(i);
        }
        if let Ok(u) = u64::try_from(sum) {
            return Value::from(u);
        }
    }
    num_value(Num::Double(x.as_f64() + y.as_f64()))
}

/// ucode's `length(v)`: bytes, items or keys; `None` for anything else.
fn uc_length(v: Option<&Value>) -> Option<usize> {
    match v? {
        Value::String(s) => Some(s.len()),
        Value::Array(a) => Some(a.len()),
        Value::Object(o) => Some(o.len()),
        Value::Null | Value::Bool(_) | Value::Number(_) => None,
    }
}

/// `a == b` between two of ucode's scalars, the way it compares them (a
/// number and a text as numbers).
pub fn loose_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Null | Value::Array(_) | Value::Object(_), _)
        | (_, Value::Null | Value::Array(_) | Value::Object(_)) => false,
        _ => {
            let (x, y) = (uc::plus(Some(a)).as_f64(), uc::plus(Some(b)).as_f64());
            x.partial_cmp(&y) == Some(std::cmp::Ordering::Equal)
        }
    }
}

// ---- UCI options as ucode sees them ------------------------------------------

/// A UCI option as a ucode value (`null`, a string, an array).
pub fn uci_value(v: Option<&UciValue>) -> Value {
    v.map_or(Value::Null, UciValue::to_ucode)
}

/// `as_list` (`adguardhome.uc`, the monitor): a list, or one value.
pub fn as_list(v: Option<&UciValue>) -> Vec<String> {
    match v {
        Some(UciValue::List(l)) => l.clone(),
        Some(UciValue::Single(s)) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// `v == 'text'`: only a single value can be.
fn is(v: Option<&UciValue>, text: &str) -> bool {
    v.and_then(UciValue::as_str) == Some(text)
}

/// `a != b` for two options (two lists are never the same).
fn differ(a: Option<&UciValue>, b: Option<&UciValue>) -> bool {
    match (a, b) {
        (None, None) => false,
        (Some(UciValue::Single(x)), Some(UciValue::Single(y))) => x != y,
        _ => true,
    }
}

/// `pkg.section.option == text` (`cursor().get(...)`).
fn get_is(p: Option<&Package>, section: &str, option: &str, text: &str) -> bool {
    is(p.and_then(|p| p.get(section, option)), text)
}

/// `/^[0-9.]+$/`.
fn digits_dots(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

// ---- the router's settings -------------------------------------------------------

/// The home network's router address (`network.lan.ipaddr`, the first of a
/// list, before any `/`).
pub fn lan_ip(network: Option<&Package>) -> String {
    let a = match network.and_then(|n| n.get("lan", "ipaddr")) {
        Some(UciValue::Single(s)) => Some(s.as_str()),
        Some(UciValue::List(l)) => l.first().map(String::as_str),
        None => None,
    };
    a.unwrap_or("192.168.1.1")
        .split('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// Its web interface's address (`LAN:3000`).
pub fn web_address(network: Option<&Package>) -> String {
    format!("{}:{WEB_PORT}", lan_ip(network))
}

/// `router` or `ap` (`milkflint.mode.mode`).
pub fn router_mode(milkflint: Option<&Package>) -> &'static str {
    if get_is(milkflint, "mode", "mode", "ap") {
        "ap"
    } else {
        "router"
    }
}

/// Whether the router answers devices' lookups itself while it doesn't
/// (`milkflint.adguardhome.fallback`).
pub fn falls_back(milkflint: Option<&Package>) -> bool {
    get_is(milkflint, "adguardhome", "fallback", "1")
}

/// Whether its web interface signs in through MilkFlint's router login
/// (unset: only when it has no settings yet).
pub fn uses_router_login(milkflint: Option<&Package>, config_exists: bool) -> bool {
    let v = milkflint.and_then(|p| p.get("adguardhome", "router_login"));
    if is(v, "1") {
        return true;
    }
    if is(v, "0") {
        return false;
    }
    !config_exists
}

/// Whether it's turned on (`adguardhome.config.enabled`).
pub fn enabled(adguardhome: Option<&Package>) -> bool {
    get_is(adguardhome, "config", "enabled", "1")
}

/// The installed package's version, from apk's database.
pub fn package_version(db: &str) -> Option<String> {
    milkflint_sys::pkgdb::apk_version_in(db, "adguardhome")
}

/// `/VmRSS:[ \t]*([0-9]+)/` of `/proc/<pid>/status`, as a number.
pub fn vm_rss_kb(status: &str) -> Option<Value> {
    let mut from = 0;
    while let Some(at) = status.get(from..).and_then(|s| s.find("VmRSS:")) {
        let start = from.saturating_add(at).saturating_add(6);
        let rest = status.get(start..).unwrap_or_default();
        let rest = rest.trim_start_matches([' ', '\t']);
        let len = rest.bytes().take_while(u8::is_ascii_digit).count();
        if len > 0 {
            return uc::to_number(rest.get(..len).unwrap_or_default()).to_json();
        }
        from = start;
    }
    None
}

/// `/(^|\n)adguardvpn:[^:]*:([0-9]+):/` of `/etc/passwd`, as a number.
pub fn passwd_uid(passwd: &str, user: &str) -> Option<String> {
    for line in passwd.split('\n') {
        let mut f = line.splitn(4, ':');
        if f.next() != Some(user) {
            continue;
        }
        let (Some(_), Some(uid), Some(_)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        if !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit()) {
            return uc::to_number(uid).to_json().map(|v| uc::template(Some(&v)));
        }
    }
    None
}

// ---- tokens, passwords, cookies -----------------------------------------------

/// `random_token(n)`: each random byte a letter or digit (`% 62`).
pub fn token_of(bytes: &[u8]) -> String {
    bytes
        .iter()
        .filter_map(|b| {
            usize::from(*b)
                .checked_rem(ABC.len())
                .and_then(|i| ABC.get(i))
        })
        .map(|&b| char::from(b))
        .collect()
}

/// What's wrong with a user name and password for its web interface:
/// `user`, `password`, or nothing.
pub fn check_password(user: Option<&str>, password: Option<&str>) -> Option<&'static str> {
    let user_ok = user.is_some_and(|u| {
        (1..=64).contains(&u.len())
            && u.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b'-'))
            && u != API_USER
    });
    if !user_ok {
        return Some("user");
    }
    let password_ok = password.is_some_and(|p| {
        (8..=72).contains(&p.len()) && !p.bytes().any(|b| b == b'\r' || b == b'\n')
    });
    if !password_ok {
        return Some("password");
    }
    None
}

/// A bcrypt hash as AdGuard Home takes one
/// (`/^\$2[aby]\$[0-9]{2}\$[./A-Za-z0-9]{53}$/`).
pub fn is_hash(h: &str) -> bool {
    let b = h.as_bytes();
    b.len() == 60
        && b.get(..2) == Some(b"$2")
        && matches!(b.get(2), Some(b'a' | b'b' | b'y'))
        && b.get(3) == Some(&b'$')
        && b.get(4..6)
            .is_some_and(|d| d.iter().all(u8::is_ascii_digit))
        && b.get(6) == Some(&b'$')
        && b.get(7..).is_some_and(|r| {
            r.iter()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'/'))
        })
}

/// `/^[A-Za-z0-9]{32}$/`.
pub fn is_token(t: &str) -> bool {
    t.len() == 32 && t.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// `/^agh_session=[0-9a-fA-F]{32,128}$/`.
pub fn is_session(c: &str) -> bool {
    c.strip_prefix("agh_session=")
        .is_some_and(|h| (32..=128).contains(&h.len()) && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The session in a `Cookie:` header
/// (`/(^|;[ \t]*)agh_session=([0-9a-fA-F]{32,128})(;|$)/`).
pub fn cookie_session(header: &str) -> Option<String> {
    header
        .split(';')
        .enumerate()
        .map(|(i, part)| {
            if i == 0 {
                part
            } else {
                part.trim_start_matches([' ', '\t'])
            }
        })
        .find(|p| is_session(p))
        .map(str::to_owned)
}

/// The first `agh_session=<hex>` of its `Set-Cookie` lines.
pub fn set_cookie_session(set_cookie: &str) -> Option<String> {
    for line in set_cookie.split('\n') {
        let mut from = 0;
        while let Some(at) = line.get(from..).and_then(|s| s.find("agh_session=")) {
            let start = from.saturating_add(at);
            let hex = start.saturating_add(12);
            let len = line
                .get(hex..)
                .unwrap_or_default()
                .bytes()
                .take_while(u8::is_ascii_hexdigit)
                .count();
            if len > 0 {
                return line.get(start..hex.saturating_add(len)).map(str::to_owned);
            }
            from = hex;
        }
    }
    None
}

/// `/^application\/json[ \t]*(;|$)/`.
pub fn is_json_type(t: &str) -> bool {
    t.strip_prefix("application/json").is_some_and(|rest| {
        let rest = rest.trim_start_matches([' ', '\t']);
        rest.is_empty() || rest.starts_with(';')
    })
}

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
/// password, then `name` with `hash` (`add_user`).
pub fn add_user(text: &str, name: &str, hash: &str) -> String {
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
            "users.api" => api_hash.map(|h| add_user(&text, API_USER, h)),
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
pub fn set_users(text: &str, user: Option<&str>, hash: Option<&str>, api_hash: &str) -> String {
    let tree = yaml::parse(text);
    let mut block = vec!["users:".to_owned()];
    if let (Some(u), Some(h)) = (user, hash) {
        block.push(format!("  - name: {}", yq(u)));
        block.push(format!("    password: {}", yq(h)));
    }
    block.push(format!("  - name: {}", yq(API_USER)));
    block.push(format!("    password: {}", yq(api_hash)));
    let next = yaml::replace_users(text, tree.as_ref(), block);
    let ttl = if user.is_some() {
        SESSION_TTL_OWN
    } else {
        SESSION_TTL_ROUTER
    };
    yaml::set(&next, "http.session_ttl", &Repl::Raw(ttl.to_owned())).unwrap_or(next)
}

// ---- its figures -------------------------------------------------------------------

/// `(s.x ?? 0)`.
fn or_zero(s: &Map<String, Value>, key: &str) -> Value {
    or_null(s.get(key)).cloned().unwrap_or_else(|| json!(0))
}

/// What it blocked: filters, safe browsing and parental control.
fn blocked_of(s: &Map<String, Value>) -> Value {
    let a = uc_add(
        &or_zero(s, "num_blocked_filtering"),
        &or_zero(s, "num_replaced_safebrowsing"),
    );
    uc_add(&a, &or_zero(s, "num_replaced_parental"))
}

fn is_days(s: &Map<String, Value>) -> bool {
    s.get("time_units").and_then(Value::as_str) == Some("days")
}

/// The page's figures from its `/control/stats` reply: lookups in its
/// window, how many it blocked, the window's hours, the average time.
pub fn stats(s: &Map<String, Value>) -> Value {
    let series = or_null(s.get("dns_queries")).map_or(Some(0), |v| uc_length(Some(v)));
    let hours = if is_days(s) {
        json!(series.unwrap_or(0).saturating_mul(24))
    } else {
        series.map_or(Value::Null, Value::from)
    };
    let avg = or_null(s.get("avg_processing_time")).map_or(Value::Null, avg_ms);
    json!({
        "queries": or_zero(s, "num_dns_queries"),
        "blocked": blocked_of(s),
        "hours": hours,
        "avg_ms": avg,
    })
}

/// `int(t * 100000 + 0.5) / 100.0`: milliseconds to two places (`null`
/// where ucode's would be NaN, which JSON can't hold).
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "ucode's int() of a double, then a double again"
)]
fn avg_ms(t: &Value) -> Value {
    // two roundings, as ucode's (not a fused multiply-add)
    let scaled = uc::plus(Some(t)).as_f64() * 100_000.0;
    let x = scaled + 0.5;
    // int(): NaN past 64 bits
    if x.is_nan() || x.abs() >= 9.223_372_036_854_776e18 {
        return Value::Null;
    }
    let cut = x.trunc() as i64;
    Number::from_f64(cut as f64 / 100.0).map_or(Value::Null, Value::Number)
}

/// A top list as it gives it (`[ { "example.com": 12 }, … ]`): the first
/// `n` whose first key is a name and whose count is an integer.
fn top_of(list: Option<&Value>, n: usize) -> Vec<Value> {
    let mut out = Vec::new();
    for e in list.and_then(Value::as_array).into_iter().flatten() {
        if out.len() >= n {
            break;
        }
        if let Some((k, v)) = e.as_object().and_then(|o| o.iter().next())
            && !k.is_empty()
            && (v.is_i64() || v.is_u64())
        {
            out.push(json!({ "name": uc::substr(k, 0, Some(253)), "count": v }));
        }
    }
    out
}

/// A series' integers, anything else 0.
fn series_of(list: Option<&Value>) -> Vec<Value> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|v| {
            if v.is_i64() || v.is_u64() {
                v.clone()
            } else {
                json!(0)
            }
        })
        .collect()
}

/// What its own dashboard shows most, from the same reply, read at `at`.
pub fn insights(s: &Map<String, Value>, at: i64) -> Value {
    let queries = series_of(s.get("dns_queries"));
    let f = series_of(s.get("blocked_filtering"));
    let sb = series_of(s.get("replaced_safebrowsing"));
    let pc = series_of(s.get("replaced_parental"));
    let zero = json!(0);
    let blocked: Vec<Value> = (0..queries.len())
        .map(|i| {
            let a = uc_add(f.get(i).unwrap_or(&zero), sb.get(i).unwrap_or(&zero));
            uc_add(&a, pc.get(i).unwrap_or(&zero))
        })
        .collect();
    json!({
        "at": at,
        "unit": if is_days(s) { "days" } else { "hours" },
        "queries": queries,
        "blocked": blocked,
        "total": or_zero(s, "num_dns_queries"),
        "total_blocked": blocked_of(s),
        "top_queried": top_of(s.get("top_queried_domains"), 10),
        "top_blocked": top_of(s.get("top_blocked_domains"), 10),
        "top_clients": top_of(s.get("top_clients"), 10),
    })
}

/// The interfaces of netifd's dump (`.interface ?? []`, a list's items).
pub fn dump_interfaces(dump: Option<&Value>) -> Vec<Value> {
    uc::prop(dump, "interface")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// `${a.address}/${a.mask}` for each of a list.
fn prefixes(list: Option<&Value>) -> Vec<Value> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|a| {
            Value::String(format!(
                "{}/{}",
                uc::template(uc::prop(Some(a), "address")),
                uc::template(uc::prop(Some(a), "mask"))
            ))
        })
        .collect()
}

/// The networks whose devices it can tell apart (the inside zones'), for
/// the page.
pub fn networks(firewall: Option<&Package>, ifaces: &[Value]) -> Vec<Value> {
    let mut inside: IndexMap<String, Value> = IndexMap::new();
    for (_, z) in firewall.into_iter().flat_map(|f| f.of_type("zone")) {
        if is(z.get("masq"), "1") || is(z.get("enabled"), "0") {
            continue;
        }
        let name = uci_value(z.get("name"));
        for n in as_list(z.get("network")) {
            drop(inside.insert(n, name.clone()));
        }
    }
    let mut out = Vec::new();
    for i in ifaces {
        let iface = uc::prop(Some(i), "interface");
        let zone = iface
            .and_then(Value::as_str)
            .and_then(|n| inside.get(n))
            .filter(|z| uc::truthy(*z));
        let Some(zone) = zone else {
            continue;
        };
        if !uc::prop(Some(i), "up").is_some_and(uc::truthy) {
            continue;
        }
        out.push(json!({
            "interface": iface.cloned().unwrap_or(Value::Null),
            "zone": zone,
            "ipv4": prefixes(uc::prop(Some(i), "ipv4-address")),
            "ipv6": prefixes(uc::prop(Some(i), "ipv6-prefix-assignment")),
        }));
    }
    out
}

/// Whether a `service list` reply has an instance of `service` running.
pub fn any_running(reply: Option<&Value>, service: &str) -> bool {
    uc::prop(uc::prop(reply, service), "instances")
        .and_then(Value::as_object)
        .is_some_and(|i| {
            i.values()
                .any(|inst| uc::prop(Some(inst), "running").is_some_and(uc::truthy))
        })
}

/// Whether its instance `inst` runs (`running == true`).
pub fn instance_running(reply: Option<&Value>, service: &str, inst: &str) -> bool {
    uc::prop(uc::prop(uc::prop(reply, service), "instances"), inst)
        .and_then(|i| uc::prop(Some(i), "running"))
        .is_some_and(|r| loose_eq(r, &Value::Bool(true)))
}

// ---- which interfaces the redirect covers (fw4's reading) -------------------------

fn fw_on(v: Option<&UciValue>) -> bool {
    matches!(
        v.and_then(UciValue::as_str),
        Some("1" | "on" | "true" | "yes")
    )
}

fn fw_off(v: Option<&UciValue>) -> bool {
    matches!(
        v.and_then(UciValue::as_str),
        Some("0" | "off" | "false" | "no")
    )
}

/// fw4's prefix match: `acc` is accept.
fn fw_accept(v: Option<&str>) -> bool {
    v.is_some_and(|s| !s.is_empty() && "accept".starts_with(&s.to_ascii_lowercase()))
}

fn fw_any_family(v: Option<&UciValue>) -> bool {
    match v {
        None => true,
        Some(UciValue::Single(s)) => matches!(s.as_str(), "any" | "all" | "*"),
        Some(UciValue::List(_)) => false,
    }
}

fn fw_words(v: Option<&UciValue>) -> Vec<String> {
    as_list(v)
        .iter()
        .flat_map(|x| {
            x.split(' ')
                .filter(|w| !w.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

const DNS_PROTOS: &[&str] = &["tcp", "udp", "tcpudp", "all", "any", "*", "6", "17"];
const OTHER_PROTOS: &[&str] = &[
    "icmp",
    "icmpv6",
    "ipv6-icmp",
    "igmp",
    "esp",
    "ah",
    "gre",
    "sctp",
    "udplite",
];
const NARROWING: &[&str] = &[
    "src_ip",
    "src_mac",
    "src_port",
    "dest_ip",
    "ipset",
    "device",
    "start_time",
    "stop_time",
    "start_date",
    "stop_date",
    "weekdays",
    "monthdays",
    "utc_time",
    "limit",
    "mark",
    "dscp",
    "helper",
    "extra",
];

/// One of the protocols carries DNS, and fw4 reads them all.
fn fw_dns_proto(v: Option<&UciValue>) -> bool {
    let protos = fw_words(v);
    if protos.is_empty() {
        return true;
    }
    let mut dns = false;
    for p in protos.iter().map(|p| p.to_ascii_lowercase()) {
        if DNS_PROTOS.contains(&p.as_str()) {
            dns = true;
        } else if !OTHER_PROTOS.contains(&p.as_str()) && !digits(&p) {
            return false;
        }
    }
    dns
}

/// A port or range that holds 53, none that leaves it out, none fw4 can't
/// read.
fn fw_port_53(v: Option<&UciValue>) -> bool {
    let ports = fw_words(v);
    if ports.is_empty() {
        return true;
    }
    let (mut has, mut not) = (false, false);
    for p in &ports {
        let neg = p.starts_with('!');
        let body = if neg {
            p.get(1..).unwrap_or_default()
        } else {
            p
        };
        let body = body.replace(':', "-");
        let r: Vec<&str> = body.split('-').collect();
        let lo = r.first().copied().unwrap_or_default();
        let hi = r.get(1).copied().unwrap_or(lo);
        if r.len() > 2 || !digits(lo) || !digits(hi) {
            return false;
        }
        if let (Some(a), Some(b)) = (uc::int_text(lo), uc::int_text(hi))
            && a <= 53
            && 53 <= b
        {
            if neg {
                not = true;
            } else {
                has = true;
            }
        }
    }
    has && !not
}

/// Whether fw4 lets every device of zone `z` reach the router on port 53
/// by itself: its input policy, or a rule from it (or every zone) with
/// nothing narrowing who may.
fn fw_accepts_dns(fw: &Package, z: &Section, input_default: Option<&UciValue>) -> bool {
    let input = z.get("input").or(input_default);
    if fw_accept(input.and_then(UciValue::as_str)) {
        return true;
    }
    let star = UciValue::Single("*".to_owned());
    fw.of_type("rule").any(|(_, r)| {
        !(fw_off(r.get("enabled"))
            || !fw_accept(r.get_str("target"))
            || r.get("dest").is_some()
            || (differ(r.get("src"), z.get("name")) && differ(r.get("src"), Some(&star)))
            || !fw_any_family(r.get("family"))
            || !fw_dns_proto(r.get("proto"))
            || !fw_port_53(r.get("dest_port"))
            || NARROWING.iter().any(|o| r.get(o).is_some()))
    })
}

/// `/^milkflint_dns_intercept(_[a-z0-9_]+)?$/`.
fn is_intercept(name: &str) -> bool {
    match name.strip_prefix("milkflint_dns_intercept") {
        Some("") => true,
        Some(rest) => rest.strip_prefix('_').is_some_and(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        }),
        None => false,
    }
}

/// The interfaces of netifd's interfaces (`l3_device ?? device`, when
/// either is there).
fn l3_devices(ifaces: &[Value]) -> IndexMap<String, Value> {
    let mut l3 = IndexMap::new();
    for i in ifaces {
        let l3d = uc::prop(Some(i), "l3_device");
        let dev = uc::prop(Some(i), "device");
        if !(l3d.is_some_and(uc::truthy) || dev.is_some_and(uc::truthy)) {
            continue;
        }
        let Some(name) = uc::prop(Some(i), "interface").and_then(Value::as_str) else {
            continue;
        };
        let d = or_null(l3d).or(dev).cloned().unwrap_or(Value::Null);
        drop(l3.insert(name.to_owned(), d));
    }
    l3
}

/// The redirect's interfaces: the inside zones' (no masquerading, the
/// router's DNS open to them), and those the DNS page's intercept covers.
pub fn zone_devices(firewall: Option<&Package>, ifaces: &[Value]) -> (Vec<String>, Vec<String>) {
    let l3 = l3_devices(ifaces);
    let Some(fw) = firewall else {
        return (Vec::new(), Vec::new());
    };
    let input_default = fw.of_type("defaults").find_map(|(_, d)| d.get("input"));
    let mut devices: IndexMap<String, Vec<String>> = IndexMap::new();
    let mut inside: Vec<String> = Vec::new();
    for (_, z) in fw.of_type("zone") {
        let mut devs = as_list(z.get("device"));
        for n in as_list(z.get("network")) {
            if let Some(d) = l3.get(&n).filter(|d| uc::truthy(*d)) {
                devs.push(uc::template(Some(d)));
            }
        }
        if let Some(name) = z.get_str("name") {
            drop(devices.insert(name.to_owned(), devs.clone()));
        }
        if !fw_on(z.get("masq"))
            && !fw_on(z.get("masq6"))
            && !fw_off(z.get("enabled"))
            && fw_accepts_dns(fw, z, input_default)
        {
            for d in devs {
                if !inside.contains(&d) {
                    inside.push(d);
                }
            }
        }
    }
    let mut caught: Vec<String> = Vec::new();
    for (_, r) in fw.of_type("redirect") {
        if !is_intercept(&r.name) || is(r.get("enabled"), "0") {
            continue;
        }
        for d in r
            .get_str("src")
            .and_then(|s| devices.get(s))
            .into_iter()
            .flatten()
        {
            if !caught.contains(d) {
                caught.push(d.clone());
            }
        }
    }
    inside.sort();
    caught.sort();
    (inside, caught)
}

fn nft_set(name: &str, ty: &str, elems: &[String], interval: bool) -> String {
    let mut s = format!("\tset {name} {{\n\t\ttype {ty}\n");
    if interval {
        s.push_str("\t\tflags interval\n\t\tauto-merge\n");
    }
    if !elems.is_empty() {
        let items: Vec<String> = elems
            .iter()
            .map(|d| {
                if ty == "ifname" {
                    ucjson::to_string(&Value::String(d.clone()))
                } else {
                    d.clone()
                }
            })
            .collect();
        s.push_str("\t\telements = { ");
        s.push_str(&items.join(", "));
        s.push_str(" }\n");
    }
    s.push_str("\t}\n");
    s
}

/// The redirect's table for `nft -f`: devices' lookups to AdGuard Home's
/// port; with tunnels' devices tunnelled, their guards and the VPN
/// dnsproxy's mark.
///
/// `vpn` is the monitor's `{ <tunnel>: { state, mark, ids, source } }`;
/// each tunnelled one gets a guard of its own, and the one whose `source`
/// is `router` (the dnsproxy's, [`served`]) its mark on what the dnsproxy
/// sends (`vpn_uid`: the account it runs as, when there is one).
pub fn ruleset(
    home: &[String],
    intercept: &[String],
    vpn: Option<&Value>,
    vpn_uid: Option<&str>,
) -> String {
    let mut text =
        format!("table inet {TABLE}\ndelete table inet {TABLE}\ntable inet {TABLE} {{\n");
    text.push_str(&nft_set("home", "ifname", home, false));
    text.push_str(&nft_set("intercept", "ifname", intercept, false));
    text.push_str("\tchain dstnat {\n");
    text.push_str("\t\ttype nat hook prerouting priority dstnat - 5; policy accept;\n");
    text.push_str("\t\tmeta l4proto { tcp, udp } th dport 53 iifname @home fib daddr type local counter redirect to :3053 comment \"MilkFlint: lookups to the router go to AdGuard Home\"\n");
    text.push_str("\t\tmeta l4proto { tcp, udp } th dport 53 iifname @intercept counter redirect to :3053 comment \"MilkFlint: the DNS page's caught lookups go to AdGuard Home\"\n");
    text.push_str("\t}\n");
    // the tunnelled ones, by name, with their marks (both checked: they go
    // into the table's text)
    let tunnelled: Vec<(&str, u32, &Value)> = vpn
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(n, w)| {
            vpn::is_tunnel_name(n)
                && matches!(
                    uc::prop(Some(*w), "state").and_then(Value::as_str),
                    Some("tunnel" | "forwarder")
                )
        })
        .filter_map(|(n, w)| Some((n.as_str(), mark_of(w)?, w)))
        .collect();
    for (name, _, w) in &tunnelled {
        let ids: Vec<String> = uc::prop(Some(*w), "ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|a| uc::template(Some(a)))
            .collect();
        let v4: Vec<String> = ids.iter().filter(|a| !a.contains(':')).cloned().collect();
        let v6: Vec<String> = ids.iter().filter(|a| a.contains(':')).cloned().collect();
        text.push_str(&nft_set(&format!("vpn4_{name}"), "ipv4_addr", &v4, true));
        text.push_str(&nft_set(&format!("vpn6_{name}"), "ipv6_addr", &v6, true));
    }
    if !tunnelled.is_empty() {
        text.push_str("\tchain vpn_guard {\n");
        text.push_str("\t\ttype filter hook prerouting priority mangle + 10; policy accept;\n");
        for (name, mark, _) in &tunnelled {
            for wh in ["fib daddr type local", "iifname @intercept"] {
                for (fam, saddr, set) in [("ipv4", "ip", "vpn4"), ("ipv6", "ip6", "vpn6")] {
                    // writing to a String can't fail
                    writeln!(
                        text,
                        "\t\tmeta mark & {} == {mark:#010x} meta l4proto {{ tcp, udp }} th dport 53 {wh} meta nfproto {fam} {saddr} saddr != @{set}_{name} counter reject comment \"MilkFlint: a device of {name} AdGuard Home doesn't know yet\"",
                        vpn::VPN_MASK
                    )
                    .unwrap_or(());
                }
            }
        }
        text.push_str("\t}\n");
    }
    let served = tunnelled
        .iter()
        .find(|(_, _, w)| uc::prop(Some(*w), "source").and_then(Value::as_str) == Some("router"));
    if let (Some((name, mark, _)), Some(uid)) = (served, vpn_uid) {
        text.push_str("\tchain vpn_out {\n");
        text.push_str("\t\ttype route hook output priority mangle; policy accept;\n");
        text.push_str("\t\tfib daddr type local return\n");
        writeln!(
            text,
            "\t\tmeta skuid {uid} meta mark set meta mark & 0x0fffffff | {mark:#010x} counter comment \"MilkFlint: the VPN devices' lookups go out through {name}\""
        )
        .unwrap_or(());
        text.push_str("\t}\n");
    }
    text.push_str("}\n");
    text
}

/// A tunnel's mark from the monitor's state (`mark`: `0x<s>0000000`, `s`
/// a slot).
fn mark_of(w: &Value) -> Option<u32> {
    let m = uc::prop(Some(w), "mark").and_then(Value::as_str)?;
    let slot = vpn::parse_slot(&format!("{m}/{}", vpn::VPN_MASK))?;
    u32::from(slot).checked_mul(0x1000_0000)
}

// ---- the devices sent through the VPN ------------------------------------------------

/// The name of tunnel `name`'s client in it: [`VPN_CLIENT`] for `wg_out`.
pub fn vpn_client_name(name: &str) -> String {
    if name == vpn::IFACE {
        VPN_CLIENT.to_owned()
    } else {
        format!("Through the VPN {name} (MilkFlint)")
    }
}

/// A tunnel's client's name ([`vpn_client_name`]), any tunnel's.
pub fn is_vpn_client(name: &str) -> bool {
    name == VPN_CLIENT
        || name
            .strip_prefix("Through the VPN ")
            .and_then(|r| r.strip_suffix(" (MilkFlint)"))
            .is_some_and(vpn::is_tunnel_name)
}

/// MilkFlint's own clients in it (the rest were made in its web interface).
pub fn own_client(name: Option<&Value>) -> bool {
    match name {
        Some(Value::String(n)) => {
            is_vpn_client(n)
                || n == NOVPN_CLIENT
                || n == ROUTER_CLIENT
                || n.starts_with(DEVCTL_PREFIX)
        }
        _ => false,
    }
}

/// What the VPN client page sends through a tunnel (`vpn_devices`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpnDevices {
    /// `all`, `only` or neither.
    pub home: Option<&'static str>,
    /// `only` those home devices.
    pub macs: Vec<String>,
    /// The devices a zone's rule leaves out (`!<mac>`; `wg_out`'s home
    /// network also `wg_out_skip`'s): `all` but those.
    pub skip: Vec<String>,
    /// The guest zones (`None` for a source that's a list).
    pub guests: Vec<Option<String>>,
}

/// Tunnel `t`'s devices, `None` with it off or for no one.
///
/// From its mark rules (`<tunnel>_mark_<zone>`, matched by the exact
/// name, and their IPv6 twins): a rule's listed MACs, else its whole zone
/// but its `!<mac>` ones.
pub fn vpn_devices(cfg: &vpn::Configs, t: &vpn::Tunnel) -> Option<VpnDevices> {
    if !cfg.on(t) {
        return None;
    }
    let mut out = VpnDevices {
        home: None,
        macs: Vec::new(),
        skip: Vec::new(),
        guests: Vec::new(),
    };
    let lc = |l: Vec<String>| -> Vec<String> { l.iter().map(|m| m.to_ascii_lowercase()).collect() };
    let rules: Vec<_> = cfg.mark_rules(t).collect();
    for (zone, six, r) in &rules {
        // a twin marks the same devices as its rule
        if *six && rules.iter().any(|(z, s, _)| z == zone && !*s) {
            continue;
        }
        let (only, not) = vpn::split_macs(&as_list(r.get("src_mac")));
        match r.get("src") {
            Some(UciValue::Single(s)) if s == "lan" => {
                if only.is_empty() {
                    out.home = Some("all");
                    out.skip.extend(lc(not));
                    if t.name == vpn::IFACE {
                        out.skip.extend(lc(cfg.legacy_skip()));
                    }
                } else {
                    out.home = Some("only");
                    out.macs = lc(only);
                }
            }
            Some(UciValue::Single(s)) if !s.is_empty() => {
                out.skip.extend(lc(not));
                if !out.guests.contains(&Some(s.clone())) {
                    out.guests.push(Some(s.clone()));
                }
            }
            Some(UciValue::List(_)) => out.guests.push(None),
            _ => {}
        }
    }
    out.skip = uniq(&out.skip);
    (out.home.is_some() || !out.guests.is_empty()).then_some(out)
}

/// An entry's list of addresses (`ids`, `skip`) as text.
fn strings_of(w: &Value, key: &str) -> Vec<String> {
    uc::prop(Some(w), key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|v| uc::template(Some(v)))
        .collect()
}

/// One of MilkFlint's VPN clients as it should be: its name, addresses
/// and upstreams.
pub type VpnClientPlan = (String, Vec<String>, Value);

/// The VPN tunnels' clients as the monitor's `vpn` needs them.
///
/// One a tunnel in priority order (no addresses: not tunnelled), then the
/// one for the devices they leave out ([`NOVPN_CLIENT`]). An address a
/// client of its web interface has (`theirs`) stays theirs; one an
/// earlier tunnel has stays its. Each entry gets its `conflicts`: the
/// names of the clients of its web interface that have its addresses.
pub fn vpn_plan(
    vpn: &mut Map<String, Value>,
    theirs: &IndexMap<String, Value>,
    domain: &str,
    direct: &[String],
) -> Vec<VpnClientPlan> {
    let tunnelled = |w: &Value| {
        matches!(
            uc::prop(Some(w), "state").and_then(Value::as_str),
            Some("tunnel" | "forwarder" | "direct")
        )
    };
    let free = |l: &[String]| -> Vec<String> {
        l.iter()
            .filter(|id| !theirs.get(*id).is_some_and(uc::truthy))
            .cloned()
            .collect()
    };
    let mut plan: Vec<VpnClientPlan> = Vec::new();
    let mut taken: Vec<String> = Vec::new();
    let mut skips: Vec<String> = Vec::new();
    for (name, w) in vpn.iter_mut() {
        let tunnel = tunnelled(w);
        let w_ids = strings_of(w, "ids");
        let conflicts: Vec<Value> = if tunnel {
            let names: Vec<Value> = w_ids
                .iter()
                .filter_map(|id| theirs.get(id))
                .filter(|n| !n.is_null())
                .cloned()
                .collect();
            uniq(&names)
        } else {
            Vec::new()
        };
        let upstreams = Value::Array(vpn_client_upstreams(w, domain, direct));
        if let Value::Object(o) = w {
            drop(o.insert("conflicts".to_owned(), Value::Array(conflicts)));
        }
        let ids: Vec<String> = if tunnel {
            free(&w_ids)
                .into_iter()
                .filter(|id| !taken.contains(id))
                .collect()
        } else {
            Vec::new()
        };
        taken.extend(ids.iter().cloned());
        if tunnel {
            skips.extend(free(&strings_of(w, "skip")));
        }
        plan.push((vpn_client_name(name), ids, upstreams));
    }
    let novpn: Vec<String> = uniq(&skips)
        .into_iter()
        .filter(|a| !taken.contains(a))
        .collect();
    plan.push((NOVPN_CLIENT.to_owned(), novpn, json!([])));
    plan
}

/// Tunnel `t` is down (`state`: its watcher's state file) with its kill
/// switch off: its devices may use the router's own DNS meanwhile.
pub fn tunnel_direct(cfg: &vpn::Configs, t: &vpn::Tunnel, state: Option<&str>) -> bool {
    if cfg.killswitch(t) {
        return false;
    }
    let st: Option<Value> = serde_json::from_str(state.unwrap_or("null")).ok();
    st.as_ref()
        .and_then(Value::as_object)
        .and_then(|o| o.get("up"))
        .is_some_and(|up| loose_eq(up, &Value::Bool(false)))
}

/// Whether tunnel `t` would have the VPN dnsproxy's answers: on, with
/// devices, and no forwarder of its own ("Use VPN's DNS" off; a WireGuard
/// tunnel's on without servers too, as before there were several).
fn wants_dnsproxy(cfg: &vpn::Configs, t: &vpn::Tunnel) -> bool {
    cfg.vpn_dns_servers(t).is_none() && (t.kind == vpn::Kind::WireGuard || !cfg.use_vpn_dns(t))
}

/// The tunnel the VPN dnsproxy serves: the first in priority order that's
/// on, has devices and wants it (`wants_dnsproxy`). The others without a
/// forwarder use its normal upstreams.
pub fn served(cfg: &vpn::Configs) -> Option<vpn::Tunnel> {
    cfg.tunnels()
        .into_iter()
        .find(|t| wants_dnsproxy(cfg, t) && vpn_devices(cfg, t).is_some())
}

/// `vpn_upstreams`: whether the DNS page's servers answer through a VPN
/// (only that counts here: the dnsproxy's arguments are the init's).
pub fn vpn_upstreams_on(milkflint: Option<&Package>, dnsproxy: Option<&Package>) -> bool {
    let mode = milkflint.and_then(|m| m.get("dns", "mode"));
    if is(mode, "encrypted") && get_is(dnsproxy, "global", "enabled", "1") {
        return !as_list(dnsproxy.and_then(|d| d.get("servers", "upstream"))).is_empty();
    }
    if is(mode, "static") {
        return as_list(milkflint.and_then(|m| m.get("dns", "managed")))
            .iter()
            .any(|s| {
                let (host, port) = s
                    .split_once('#')
                    .map_or((s.as_str(), None), |(h, p)| (h, Some(p)));
                !host.is_empty()
                    && host
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
                    && port.is_none_or(digits)
            });
    }
    false
}

/// A tunnel's client's upstreams in it.
///
/// dnsmasq for the home domain and the direct sites, then its forwarder
/// or the VPN dnsproxy (`port`; or, while the tunnel is down without a
/// kill switch, the router's own DNS).
pub fn vpn_client_upstreams(w: &Value, domain: &str, direct: &[String]) -> Vec<Value> {
    let mut out = vec![json!(format!("[/{domain}/]{DNSMASQ}"))];
    out.extend(direct.iter().map(|d| json!(format!("[/{d}/]{DNSMASQ}"))));
    if uc::prop(Some(w), "state").and_then(Value::as_str) == Some("direct") {
        out.push(json!(DNSMASQ));
    } else {
        let port = or_null(uc::prop(Some(w), "port"))
            .map_or_else(|| VPN_PORT.to_string(), |p| uc::template(Some(p)));
        out.push(json!(format!("127.0.0.1:{port}")));
    }
    out
}

/// An address's network (`net4`), for netifd's addresses.
pub fn net4(addr: &str, bits: u64) -> Option<String> {
    let ip: std::net::Ipv4Addr = addr.parse().ok()?;
    let bits = u32::try_from(bits).ok().filter(|b| *b <= 32)?;
    let mask = u32::MAX
        .checked_shl(32_u32.saturating_sub(bits))
        .unwrap_or(0);
    let net = std::net::Ipv4Addr::from(u32::from(ip) & mask);
    Some(format!("{net}/{bits}"))
}

/// Whether an IPv4 address is in `a.b.c.d/n` (`in_subnet4`).
pub fn in_subnet4(ip: &str, cidr: &str) -> bool {
    if ip.contains(':') {
        return false;
    }
    let Some((net, bits)) = cidr.split_once('/') else {
        return false;
    };
    if !digits_dots(net) || !digits(bits) {
        return false;
    }
    let n = |a: &str| -> Option<u64> {
        a.split('.').try_fold(0_u64, |v, x| {
            v.checked_mul(256)?.checked_add(
                uc::to_number(x)
                    .as_i64()
                    .and_then(|i| u64::try_from(i).ok())?,
            )
        })
    };
    let Some(bits) = uc::int_text(bits)
        .and_then(|b| u32::try_from(b).ok())
        .filter(|b| *b <= 32)
    else {
        return false;
    };
    let size = 1_u64.checked_shl(32_u32.saturating_sub(bits)).unwrap_or(1);
    match (n(ip), n(net)) {
        (Some(a), Some(b)) => a.checked_div(size) == b.checked_div(size),
        _ => false,
    }
}

/// The subnets of a zone's networks that are up (`zone_subnets`).
pub fn zone_subnets(
    firewall: Option<&Package>,
    zone: Option<&str>,
    ifaces: &[Value],
) -> Vec<String> {
    let mut nets: Vec<String> = Vec::new();
    for (_, z) in firewall.into_iter().flat_map(|f| f.of_type("zone")) {
        if zone.is_some() && z.get_str("name") == zone {
            nets.extend(as_list(z.get("network")));
        }
    }
    let mut out = Vec::new();
    for i in ifaces {
        let Some(name) = uc::prop(Some(i), "interface").and_then(Value::as_str) else {
            continue;
        };
        if !nets.iter().any(|n| n == name) || !uc::prop(Some(i), "up").is_some_and(uc::truthy) {
            continue;
        }
        for a in uc::prop(Some(i), "ipv4-address")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let addr = uc::prop(Some(a), "address").and_then(Value::as_str);
            let mask = uc::prop(Some(a), "mask").and_then(Value::as_u64);
            if let Some(cidr) = addr.zip(mask).and_then(|(ip, bits)| net4(ip, bits)) {
                out.push(cidr);
            }
        }
        out.extend(
            prefixes(uc::prop(Some(i), "ipv6-prefix-assignment"))
                .iter()
                .map(|p| uc::template(Some(p))),
        );
    }
    out
}

/// The addresses the devices with these MACs use now (`addresses_of`):
/// IPv4 from dnsmasq's leases, the fixed ones (dhcp host sections), and
/// `ip neigh show`'s (IPv6's too, not link-local), sorted.
pub fn addresses_of(
    macs: &[String],
    leases: &str,
    dhcp: Option<&Package>,
    neigh: &str,
) -> Vec<String> {
    let want: Vec<String> = macs.iter().map(|m| m.to_ascii_lowercase()).collect();
    let mut out: Vec<String> = Vec::new();
    let mut add = |a: &str| {
        if !a.is_empty() && !out.iter().any(|x| x == a) {
            out.push(a.to_owned());
        }
    };
    for line in leases.split('\n') {
        let f: Vec<&str> = uc::trim(line)
            .split([' ', '\t'])
            .filter(|w| !w.is_empty())
            .collect();
        if let (Some(mac), Some(ip)) = (f.get(1), f.get(2))
            && want.contains(&mac.to_ascii_lowercase())
            && digits_dots(ip)
        {
            add(ip);
        }
    }
    for (_, h) in dhcp.into_iter().flat_map(|d| d.of_type("host")) {
        for m in as_list(h.get("mac")) {
            if let Some(ip) = h.get_str("ip")
                && want.contains(&m.to_ascii_lowercase())
                && digits_dots(ip)
            {
                add(ip);
            }
        }
    }
    // /^([0-9a-f:.]+) dev \S+ lladdr ([0-9a-f:]+)/
    for line in neigh.split('\n') {
        let Some((ip, rest)) = line.split_once(' ') else {
            continue;
        };
        if ip.is_empty()
            || !ip
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b':' || b == b'.')
        {
            continue;
        }
        let Some(rest) = rest.strip_prefix("dev ") else {
            continue;
        };
        let dev_len = rest
            .bytes()
            .take_while(|b| !b.is_ascii_whitespace())
            .count();
        if dev_len == 0 {
            continue;
        }
        let Some(rest) = rest.get(dev_len..).and_then(|r| r.strip_prefix(" lladdr ")) else {
            continue;
        };
        let len = rest
            .bytes()
            .take_while(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b) || *b == b':')
            .count();
        let mac = rest.get(..len).unwrap_or_default();
        if !mac.is_empty()
            && want.iter().any(|w| w == mac)
            && !ip.starts_with("fe80:")
            && mac != "00:00:00:00:00:00"
        {
            add(ip);
        }
    }
    out.sort();
    out
}

/// A person on the Device control page with `SafeSearch` on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// Their section (`devctl_xxxx`).
    pub id: String,
    /// Their name as AdGuard Home's client is called (their first device's
    /// MAC when they have none).
    pub name: String,
    /// Their devices.
    pub macs: Vec<String>,
}

/// `/^devctl_[a-z0-9]{4}$/`.
fn is_person(name: &str) -> bool {
    name.strip_prefix("devctl_").is_some_and(|s| {
        s.len() == 4
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

/// Device control's people with `SafeSearch` on and devices.
pub fn people(milkflint: Option<&Package>) -> Vec<Person> {
    let mut out = Vec::new();
    for (_, p) in milkflint.into_iter().flat_map(|m| m.of_type("person")) {
        if !is(p.get("safesearch"), "1") || !is_person(&p.name) {
            continue;
        }
        let macs: Vec<String> = as_list(p.get("device"))
            .iter()
            .map(|m| m.to_ascii_lowercase())
            .collect();
        let Some(first) = macs.first() else {
            continue;
        };
        let name = p
            .get("name")
            .map_or_else(|| first.clone(), |v| uc::template(Some(&v.to_ucode())));
        out.push(Person {
            id: p.name.clone(),
            name,
            macs,
        });
    }
    out
}

/// ucode's `uniq`: each once, in order.
pub fn uniq<T: PartialEq + Clone>(items: &[T]) -> Vec<T> {
    let mut out: Vec<T> = Vec::with_capacity(items.len());
    for i in items {
        if !out.contains(i) {
            out.push(i.clone());
        }
    }
    out
}

/// `sprintf('%J', sort([ ...ids ]))`: a client's addresses in a form two
/// lists compare in.
pub fn sorted_json(ids: Option<&Value>) -> String {
    let mut v: Vec<Value> = ids.and_then(Value::as_array).cloned().unwrap_or_default();
    milkflint_core::uc_sort::sort_by(&mut v, |a, b| {
        uc::template(Some(a)).cmp(&uc::template(Some(b)))
    });
    ucjson::to_string(&Value::Array(v))
}

// ---- the health check, and its API's replies --------------------------------------------

/// `healthcheck.adguardhome.test. A`, with `id`.
pub fn healthcheck_query(id: u16) -> Vec<u8> {
    let mut q = id.to_be_bytes().to_vec();
    q.extend_from_slice(&[1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in ["healthcheck", "adguardhome", "test"] {
        q.push(u8::try_from(label.len()).unwrap_or(0));
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]);
    q
}

/// A reply to it: its id, the reply bit.
pub fn is_healthcheck_reply(d: &[u8], id: u16) -> bool {
    d.len() >= 12
        && d.get(..2) == Some(&id.to_be_bytes()[..])
        && d.get(2).is_some_and(|b| b & 0x80 != 0)
}

/// One HTTP reply from its web interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// Its status (0 when the first line isn't one).
    pub status: u64,
    /// Its headers by lower-case name (`set-cookie`s one a line).
    pub headers: IndexMap<String, String>,
    /// What follows them.
    pub body: String,
}

/// A whole HTTP/1.0 reply.
pub fn parse_reply(raw: &[u8]) -> Option<Reply> {
    let at = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(raw.get(..at)?).into_owned();
    let body = String::from_utf8_lossy(raw.get(at.saturating_add(4)..)?).into_owned();
    let mut lines = head.split("\r\n");
    let status = status_of(lines.next().unwrap_or_default());
    let mut headers: IndexMap<String, String> = IndexMap::new();
    for l in lines {
        let Some((name, v)) = l.split_once(':').filter(|(n, _)| !n.is_empty()) else {
            continue;
        };
        let name = name.to_ascii_lowercase();
        let v = v.trim_start_matches(' ');
        let joined = match headers.get(&name) {
            Some(old) if name == "set-cookie" => format!("{old}\n{v}"),
            _ => v.to_owned(),
        };
        drop(headers.insert(name, joined));
    }
    Some(Reply {
        status,
        headers,
        body,
    })
}

/// `/^HTTP\/[0-9.]+ ([0-9]+)/`.
fn status_of(line: &str) -> u64 {
    let Some(rest) = line.strip_prefix("HTTP/") else {
        return 0;
    };
    let v = rest
        .bytes()
        .take_while(|b| b.is_ascii_digit() || *b == b'.')
        .count();
    if v == 0 {
        return 0;
    }
    let Some(rest) = rest.get(v..).and_then(|r| r.strip_prefix(' ')) else {
        return 0;
    };
    let len = rest.bytes().take_while(u8::is_ascii_digit).count();
    rest.get(..len)
        .filter(|d| !d.is_empty())
        .map_or(0, |d| d.parse::<u64>().unwrap_or(u64::MAX))
}

/// `api()`'s reading of a 200 reply's body: its JSON, or `true` (empty, or
/// not JSON).
pub fn body_value(body: &str) -> Value {
    if uc::trim(body).is_empty() {
        return Value::Bool(true);
    }
    serde_json::from_str(body).unwrap_or(Value::Bool(true))
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;

    fn pkg(name: &str, text: &str) -> Package {
        Package::parse(name, text).unwrap()
    }

    #[test]
    fn first_settings_check_clean() {
        let text = yaml_config(None, None, "$2b$10$x", "192.168.1.1:3000");
        let t = yaml::parse(&text);
        assert_eq!(
            check_settings(t.as_ref(), "192.168.1.1:3000", true),
            Vec::<Issue>::new()
        );
        let keys: Vec<_> = check_settings(t.as_ref(), "192.168.1.1:3000", false)
            .iter()
            .map(|i| i.key)
            .collect();
        assert_eq!(keys, vec!["users"]);
        let own = yaml_config(
            Some("admin"),
            Some("$2b$10$y"),
            "$2b$10$x",
            "192.168.1.1:3000",
        );
        assert!(own.contains("  session_ttl: 720h\nusers:\n  - name: \"admin\"\n    password: \"$2b$10$y\"\n  - name: \"milkflint\""));
        assert_eq!(
            check_settings(yaml::parse(&own).as_ref(), "192.168.1.1:3000", false),
            Vec::<Issue>::new()
        );
        assert!(own.ends_with("schema_version: 34\n"));
    }

    #[test]
    fn finds_and_puts_back_what_changed() {
        let text = yaml_config(None, None, "$2b$10$x", "192.168.1.1:3000")
            .replace("  port: 3053", "  port: 5300")
            .replace(
                "    - 127.0.0.1:53\n  upstream_dns_file",
                "    - https://dns.quad9.net/dns-query\n  upstream_dns_file",
            )
            .replace("dhcp:\n  enabled: false", "dhcp:\n  enabled: true")
            .replace("  cache_enabled: true", "  cache_enabled: false")
            .replace("  fallback_dns: []", "  fallback_dns:\n    - 9.9.9.9")
            .replace(
                "users:\n  - name: \"milkflint\"\n    password: \"$2b$10$x\"\n",
                "users: []\n",
            );
        let t = yaml::parse(&text);
        let issues = check_settings(t.as_ref(), "10.0.0.1:3000", true);
        let keys: Vec<_> = issues.iter().map(|i| i.key).collect();
        assert_eq!(
            keys,
            vec![
                "dns.port",
                "http.address",
                "dhcp.enabled",
                "dns.upstream_dns",
                "dns.bootstrap_dns",
                "dns.cache_enabled",
                "users.api"
            ]
        );
        assert_eq!(
            issues[0].what,
            "Its DNS port is 5300, not 3053: your devices\u{2019} lookups don\u{2019}t reach it."
        );
        let fixed = repair_settings(&text, &issues, Some("$2b$10$z"));
        let left = check_settings(yaml::parse(&fixed).as_ref(), "10.0.0.1:3000", true);
        assert_eq!(left, Vec::<Issue>::new());
        assert!(fixed.contains("users:\n  - name: \"milkflint\"\n    password: \"$2b$10$z\"\n"));
    }

    #[test]
    fn set_users_and_add_user() {
        let text = "http:\n  address: a\n  session_ttl: 1h\nusers:\n  - name: old\n    password: p\n  - name: milkflint\n    password: q\ndns:\n  port: 3053\n";
        let t = set_users(text, Some("me"), Some("H"), "A");
        assert_eq!(
            t,
            "http:\n  address: a\n  session_ttl: 720h\nusers:\n  - name: \"me\"\n    password: \"H\"\n  - name: \"milkflint\"\n    password: \"A\"\ndns:\n  port: 3053\n"
        );
        let t = add_user(text, "milkflint", "B");
        assert!(t.contains("users:\n  - name: \"old\"\n    password: \"p\"\n  - name: \"milkflint\"\n    password: \"B\"\ndns:"));
        // no users key: added at the end of the file's map
        let t = set_users("dns:\n  port: 1\n", None, None, "A");
        assert_eq!(
            t,
            "dns:\n  port: 1\nusers:\n  - name: \"milkflint\"\n    password: \"A\"\n"
        );
    }

    #[test]
    fn passwords_and_tokens() {
        assert_eq!(check_password(Some("admin"), Some("long enough")), None);
        assert_eq!(
            check_password(Some("milkflint"), Some("long enough")),
            Some("user")
        );
        assert_eq!(check_password(Some(""), Some("long enough")), Some("user"));
        assert_eq!(
            check_password(Some("a b"), Some("long enough")),
            Some("user")
        );
        assert_eq!(check_password(None, Some("long enough")), Some("user"));
        assert_eq!(
            check_password(Some("admin"), Some("short")),
            Some("password")
        );
        assert_eq!(
            check_password(Some("admin"), Some("long\nenough")),
            Some("password")
        );
        assert_eq!(
            check_password(Some("admin"), Some(&"x".repeat(73))),
            Some("password")
        );
        assert_eq!(
            check_password(Some(&"a".repeat(65)), Some("long enough")),
            Some("user")
        );
        assert!(is_hash(
            "$2b$10$abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ."
        ));
        assert!(!is_hash(
            "$2x$10$abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ."
        ));
        assert_eq!(token_of(&[0, 61, 62, 255]), "A9AH");
        assert_eq!(
            cookie_session(&format!("a=b; agh_session={}; c=d", "a".repeat(32))),
            Some(format!("agh_session={}", "a".repeat(32)))
        );
        assert_eq!(cookie_session("agh_session=abc"), None);
        assert_eq!(
            set_cookie_session("x=1\nagh_session=zz; agh_session=0aF; Path=/"),
            Some("agh_session=0aF".into())
        );
        assert!(
            is_json_type("application/json; charset=utf-8") && is_json_type("application/json \t")
        );
        assert!(!is_json_type("application/jsonx") && !is_json_type(" application/json"));
    }

    #[test]
    fn figures_as_ucode_adds_them() {
        let s = json!({ "num_dns_queries": 10, "num_blocked_filtering": 2, "num_replaced_safebrowsing": "1",
            "num_replaced_parental": null, "time_units": "days", "dns_queries": [1, 2], "avg_processing_time": 0.012_345_6,
            "blocked_filtering": [1, 1.5], "top_queried_domains": [ { "a.example": 3, "b": 1 }, { "": 2 }, { "c": 1.0 }, 5, { "d": 2 } ] });
        let o = s.as_object().unwrap();
        assert_eq!(
            stats(o),
            json!({ "queries": 10, "blocked": "210", "hours": 48, "avg_ms": 12.35 })
        );
        let i = insights(o, 7);
        assert_eq!(i["blocked"], json!([1, 0]));
        assert_eq!(
            i["top_queried"],
            json!([{ "name": "a.example", "count": 3 }, { "name": "d", "count": 2 }])
        );
        assert_eq!(i["unit"], json!("days"));
        let h = json!({ "dns_queries": 5 });
        assert_eq!(stats(h.as_object().unwrap())["hours"], Value::Null);
        assert_eq!(uc_add(&json!(1), &json!(2.5)), json!(3.5));
        assert_eq!(uc_add(&json!(true), &json!(1)), json!(2));
        assert_eq!(uc_add(&json!("x"), &json!(1.0)), json!("x1"));
    }

    #[test]
    fn zones_as_fw4_reads_them() {
        let fw = pkg(
            "firewall",
            "config defaults\n\toption input 'REJECT'\nconfig zone\n\toption name 'lan'\n\tlist network 'lan'\n\toption input 'ACCEPT'\nconfig zone\n\toption name 'wan'\n\tlist network 'wan'\n\toption input 'REJECT'\n\toption masq '1'\nconfig zone\n\toption name 'guest'\n\tlist network 'guest'\n\toption input 'REJECT'\nconfig rule\n\toption src 'guest'\n\toption dest_port '50-60'\n\toption target 'ACCEPT'\nconfig zone\n\toption name 'iot'\n\tlist network 'iot'\nconfig rule\n\toption src 'iot'\n\toption dest_port '53'\n\toption src_ip '10.0.0.1'\n\toption target 'ACCEPT'\nconfig redirect 'milkflint_dns_intercept_iot'\n\toption src 'iot'\n",
        );
        let ifaces = vec![
            json!({ "interface": "lan", "l3_device": "br-lan" }),
            json!({ "interface": "wan", "device": "eth1" }),
            json!({ "interface": "guest", "l3_device": "br-guest" }),
            json!({ "interface": "iot", "l3_device": "", "device": "br-iot" }),
        ];
        let (home, intercept) = zone_devices(Some(&fw), &ifaces);
        assert_eq!(home, vec!["br-guest".to_owned(), "br-lan".to_owned()]);
        assert_eq!(intercept, Vec::<String>::new());
        assert!(fw_port_53(Some(&UciValue::Single("50:60".into()))));
        assert!(!fw_port_53(Some(&UciValue::Single("53 !53".into()))));
        assert!(!fw_port_53(Some(&UciValue::Single("x".into()))));
        assert!(fw_dns_proto(Some(&UciValue::Single("icmp udp".into()))));
        assert!(!fw_dns_proto(Some(&UciValue::Single("icmp".into()))));
        assert!(!fw_dns_proto(Some(&UciValue::Single("udp bogus".into()))));
        assert!(fw_accept(Some("acc")) && !fw_accept(Some("")) && !fw_accept(Some("accepts")));
    }

    #[test]
    fn ruleset_as_the_monitor_writes_it() {
        let r = ruleset(&["br-lan".into()], &[], None, None);
        assert!(r.starts_with("table inet milkflint_adguardhome\ndelete table inet milkflint_adguardhome\ntable inet milkflint_adguardhome {\n\tset home {\n\t\ttype ifname\n\t\telements = { \"br-lan\" }\n\t}\n\tset intercept {\n\t\ttype ifname\n\t}\n"));
        assert!(!r.contains("vpn_guard"));
        let v = json!({ "wg_out": {
            "state": "tunnel", "mark": "0x10000000", "source": "router",
            "ids": ["192.168.1.0/24", "fd00::/64"]
        } });
        let r = ruleset(&[], &[], Some(&v), Some("854"));
        assert!(r.contains("\tset vpn4_wg_out {\n\t\ttype ipv4_addr\n\t\tflags interval\n\t\tauto-merge\n\t\telements = { 192.168.1.0/24 }\n\t}\n"));
        assert!(r.contains(
            "\t\tmeta skuid 854 meta mark set meta mark & 0x0fffffff | 0x10000000 counter"
        ));
        assert!(r.contains("\t\tmeta mark & 0xf0000000 == 0x10000000 meta l4proto { tcp, udp } th dport 53 fib daddr type local meta nfproto ipv4 ip saddr != @vpn4_wg_out counter reject"));
        assert!(r.ends_with("\t}\n}\n"));
        // two tunnels: a guard each; the dnsproxy's mark is the one it serves
        let v = json!({
            "ovpn_out": { "state": "forwarder", "mark": "0x20000000", "source": "vpn", "ids": ["192.168.8.0/24"] },
            "wg_out3": { "state": "tunnel", "mark": "0x30000000", "source": "router", "ids": ["192.168.1.7"] },
            "wg_out": { "state": "automatic", "mark": "0x10000000" },
            "wg_out2": { "state": "direct", "mark": "0x40000000", "ids": ["192.168.1.9"] },
            "bad": { "state": "tunnel", "mark": "0x50000000", "ids": [] },
            "wg_out4": { "state": "tunnel", "mark": "0x50000000; drop", "ids": [] }
        });
        let r = ruleset(&[], &[], Some(&v), Some("854"));
        assert_eq!(r.matches("counter reject").count(), 8);
        assert!(r.contains("@vpn4_ovpn_out") && r.contains("@vpn6_wg_out3"));
        assert!(r.contains("== 0x20000000 ") && r.contains("== 0x30000000 "));
        assert!(
            !r.contains("0x40000000") && !r.contains("0x50000000") && !r.contains("vpn4_wg_out ")
        );
        assert!(r.contains("meta mark & 0x0fffffff | 0x30000000 counter comment \"MilkFlint: the VPN devices' lookups go out through wg_out3\""));
        // without the account, no mark
        assert!(!ruleset(&[], &[], Some(&v), None).contains("chain vpn_out"));
    }

    fn vpn_cfg(net: &str, fw: &str, mf: &str) -> vpn::Configs {
        vpn::Configs {
            network: Some(pkg("network", net)),
            firewall: Some(pkg("firewall", fw)),
            milkflint: Some(pkg("milkflint", mf)),
            openvpn: Some(pkg(
                "openvpn",
                "config openvpn 'ovpn_out'\n\toption enabled '1'\n",
            )),
            ..vpn::Configs::default()
        }
    }

    #[test]
    fn a_tunnels_devices_and_the_others() {
        let net = "config interface 'wg_out'\n\toption proto 'wireguard'\n\
                   config interface 'ovpn_out'\n\toption proto 'none'\n\
                   config rule 'ovpn_out_via'\n\toption mark '0x20000000/0xf0000000'\n";
        // ovpn_out: every home device but two, and the guest network; the
        // IPv6 twin isn't counted twice. wg_out: one of the two, and its
        // old every-device-but list doesn't count for ovpn_out
        let fw = "config rule 'ovpn_out_mark_lan'\n\toption src 'lan'\n\tlist src_mac '!AA:BB:CC:00:00:01'\n\tlist src_mac '!aa:bb:cc:00:00:02'\n\
                  config rule 'ovpn_out_mark6_lan'\n\toption src 'lan'\n\tlist src_mac '!AA:BB:CC:00:00:01'\n\tlist src_mac '!aa:bb:cc:00:00:02'\n\
                  config rule 'ovpn_out_mark_guest'\n\toption src 'guest'\n\
                  config rule 'ovpn_out_mark6_guest'\n\toption src 'guest'\n\
                  config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\tlist src_mac 'aa:bb:cc:00:00:01'\n\
                  config rule 'wg_out_skip'\n\tlist src_mac 'aa:bb:cc:00:00:09'\n";
        let c = vpn_cfg(net, fw, "");
        let o = c.tunnel("ovpn_out").unwrap();
        assert_eq!(
            vpn_devices(&c, &o),
            Some(VpnDevices {
                home: Some("all"),
                macs: Vec::new(),
                skip: vec!["aa:bb:cc:00:00:01".into(), "aa:bb:cc:00:00:02".into()],
                guests: vec![Some("guest".into())],
            })
        );
        let w = c.tunnel("wg_out").unwrap();
        let d = vpn_devices(&c, &w).unwrap();
        assert_eq!(
            (d.home, d.macs, d.skip),
            (
                Some("only"),
                vec!["aa:bb:cc:00:00:01".to_owned()],
                Vec::new()
            )
        );
        // wg_out's every-device-but, from before there were several
        let old = "config rule 'wg_out_mark_lan'\n\toption src 'lan'\nconfig rule 'wg_out_skip'\n\tlist src_mac 'AA:BB:CC:00:00:09'\n";
        let c = vpn_cfg(net, old, "");
        let d = vpn_devices(&c, &c.tunnel("wg_out").unwrap()).unwrap();
        assert_eq!(
            (d.home, d.skip),
            (Some("all"), vec!["aa:bb:cc:00:00:09".to_owned()])
        );
        assert_eq!(vpn_devices(&c, &c.tunnel("ovpn_out").unwrap()), None);
        // the OpenVPN instance off
        let mut off = vpn_cfg(net, fw, "");
        off.openvpn = None;
        assert_eq!(vpn_devices(&off, &o), None);
    }

    #[test]
    fn the_clients_of_several_tunnels() {
        let mut vpn: Map<String, Value> = serde_json::from_value(json!({
            "wg_out": { "state": "tunnel", "port": 5455, "ids": ["192.168.1.7", "192.168.1.8"], "skip": [] },
            "ovpn_out": { "state": "forwarder", "port": 5456, "ids": ["192.168.1.0/24", "192.168.1.8", "192.168.9.0/24"],
                          "skip": ["192.168.1.7", "192.168.1.20", "192.168.1.21"] },
            "wg_out2": { "state": "automatic", "mark": "0x30000000" }
        }))
        .unwrap();
        let mut theirs = IndexMap::new();
        drop(theirs.insert("192.168.9.0/24".to_owned(), json!("Kids")));
        drop(theirs.insert("192.168.1.21".to_owned(), json!("Printer")));
        let plan = vpn_plan(&mut vpn, &theirs, "lan", &[]);
        assert_eq!(
            plan,
            vec![
                (
                    VPN_CLIENT.to_owned(),
                    vec!["192.168.1.7".to_owned(), "192.168.1.8".to_owned()],
                    json!(["[/lan/]127.0.0.1:53", "127.0.0.1:5455"])
                ),
                (
                    "Through the VPN ovpn_out (MilkFlint)".to_owned(),
                    vec!["192.168.1.0/24".to_owned()],
                    json!(["[/lan/]127.0.0.1:53", "127.0.0.1:5456"])
                ),
                (
                    "Through the VPN wg_out2 (MilkFlint)".to_owned(),
                    Vec::new(),
                    json!(["[/lan/]127.0.0.1:53", "127.0.0.1:5454"])
                ),
                (
                    NOVPN_CLIENT.to_owned(),
                    vec!["192.168.1.20".to_owned()],
                    json!([])
                ),
            ],
            "an address wg_out has first stays its; theirs stay theirs"
        );
        assert_eq!(vpn["ovpn_out"]["conflicts"], json!(["Kids"]));
        assert_eq!(vpn["wg_out"]["conflicts"], json!([]));
        assert!(own_client(Some(&json!(
            "Through the VPN ovpn_out (MilkFlint)"
        ))));
        assert!(own_client(Some(&json!(VPN_CLIENT))));
        assert!(!own_client(Some(&json!(
            "Through the VPN kids (MilkFlint)"
        ))));
        assert!(is_vpn_client("Through the VPN wg_out16 (MilkFlint)"));
        assert!(!is_vpn_client("Through the VPN wg_out17 (MilkFlint)"));
    }

    #[test]
    fn vpn_and_people() {
        let net = "config interface 'wg_out'\n\toption proto 'wireguard'\n";
        let fw = "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\tlist src_mac 'AA:BB:CC:DD:EE:FF'\nconfig rule 'wg_out_mark_guest'\n\toption src 'guest'\n";
        let c = vpn_cfg(net, fw, "");
        let t = c.tunnel("wg_out").unwrap();
        let d = vpn_devices(&c, &t).unwrap();
        assert_eq!(d.home, Some("only"));
        assert_eq!(d.macs, vec!["aa:bb:cc:dd:ee:ff".to_owned()]);
        assert_eq!(d.guests, vec![Some("guest".to_owned())]);
        assert!(!c.killswitch(&t));
        // ("follow" checks)
        assert!(tunnel_direct(&c, &t, Some("{\"up\":false}")));
        assert!(!tunnel_direct(&c, &t, Some("{\"up\":true,\"since\":1}")));
        assert!(!tunnel_direct(&c, &t, None));
        assert!(tunnel_direct(&c, &t, Some("{\"up\":0}")));
        assert!(!tunnel_direct(&c, &t, Some("not json")));
        let kill = vpn_cfg(
            &format!("{net}config interface 'wg_out_kill'\n\toption proto 'none'\n"),
            fw,
            "",
        );
        assert!(kill.killswitch(&t) && !tunnel_direct(&kill, &t, Some("{\"up\":false}")));
        let w = json!({ "state": "tunnel", "port": 5455 });
        assert_eq!(
            vpn_client_upstreams(&w, "lan", &["bbc.co.uk".into()]),
            vec![
                json!("[/lan/]127.0.0.1:53"),
                json!("[/bbc.co.uk/]127.0.0.1:53"),
                json!("127.0.0.1:5455")
            ]
        );
        let direct = json!({ "state": "direct", "port": 5455 });
        assert_eq!(
            vpn_client_upstreams(&direct, "lan", &[]),
            vec![json!("[/lan/]127.0.0.1:53"), json!("127.0.0.1:53")]
        );
        assert_eq!(
            vpn_client_upstreams(&json!({ "state": "forwarder" }), "home", &[]),
            vec![json!("[/home/]127.0.0.1:53"), json!("127.0.0.1:5454")]
        );
        assert_eq!(net4("192.168.1.77", 24), Some("192.168.1.0/24".into()));
        assert!(
            in_subnet4("192.168.1.77", "192.168.1.0/24")
                && !in_subnet4("192.168.2.1", "192.168.1.0/24")
        );
        let leases = "1 aa:bb:cc:dd:ee:ff 192.168.1.50 laptop *\n";
        let neigh = "192.168.1.51 dev br-lan lladdr aa:bb:cc:dd:ee:ff STALE\nfe80::1 dev br-lan lladdr aa:bb:cc:dd:ee:ff STALE\nfd00::5 dev br-lan lladdr aa:bb:cc:dd:ee:ff REACHABLE\n";
        assert_eq!(
            addresses_of(&["AA:BB:CC:DD:EE:FF".into()], leases, None, neigh),
            vec![
                "192.168.1.50".to_owned(),
                "192.168.1.51".to_owned(),
                "fd00::5".to_owned()
            ]
        );
        let mf = pkg(
            "milkflint",
            "config person 'devctl_ab12'\n\toption safesearch '1'\n\tlist device 'AA:BB:CC:DD:EE:01'\nconfig person 'devctl_x'\n\toption safesearch '1'\n\tlist device 'AA:BB:CC:DD:EE:02'\n",
        );
        assert_eq!(
            people(Some(&mf)),
            vec![Person {
                id: "devctl_ab12".into(),
                name: "aa:bb:cc:dd:ee:01".into(),
                macs: vec!["aa:bb:cc:dd:ee:01".into()]
            }]
        );
    }

    #[test]
    fn replies_and_packets() {
        let r = parse_reply(
            b"HTTP/1.1 200 OK\r\nSet-Cookie: a=1\r\nset-cookie: agh_session=ab\r\nX:  y\r\n\r\n{}",
        )
        .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(
            r.headers.get("set-cookie").map(String::as_str),
            Some("a=1\nagh_session=ab")
        );
        assert_eq!(r.headers.get("x").map(String::as_str), Some("y"));
        assert_eq!(parse_reply(b"HTTP/1.1 200 OK\r\n"), None);
        assert_eq!(status_of("HTTP/1.0  200"), 0);
        assert_eq!(body_value(" "), json!(true));
        assert_eq!(body_value("{\"a\":1} x"), json!(true));
        assert_eq!(body_value("[1]"), json!([1]));
        let q = healthcheck_query(0x4107);
        assert_eq!(&q[..4], &[0x41, 0x07, 1, 0]);
        assert_eq!(q.len(), 46);
        let mut reply = q.clone();
        reply[2] |= 0x80;
        assert!(is_healthcheck_reply(&reply, 0x4107) && !is_healthcheck_reply(&q, 0x4107));
        assert_eq!(
            package_version("P:x\nV:1\n\nP:adguardhome\nV:1.0.0-r1001\nA:aarch64"),
            Some("1.0.0-r1001".into())
        );
        assert_eq!(package_version("XP:adguardhome\nV:1\n"), None);
        assert_eq!(
            vm_rss_kb("Name:\tA\nVmRSS:\t  1234 kB\n"),
            Some(json!(1234))
        );
        assert_eq!(
            passwd_uid(
                "root:x:0:0\nadguardvpn:x:854:854:a:/:/bin/false\n",
                "adguardvpn"
            ),
            Some("854".into())
        );
    }

    mod props {
        use proptest::prelude::*;

        use super::super::*;

        proptest! {
            #[test]
            fn yaml_never_panics(text in "[ a-z:#\\-'\"\\[\\],\n]{0,200}") {
                let t = yaml::parse(&text);
                let _ = check_settings(t.as_ref(), "1.2.3.4:3000", true);
                let fixes = check_settings(t.as_ref(), "1.2.3.4:3000", false);
                let _ = repair_settings(&text, &fixes, Some("h"));
                let _ = set_users(&text, Some("u"), Some("h"), "a");
            }

            #[test]
            fn replies_never_panic(raw in proptest::collection::vec(any::<u8>(), 0..300)) {
                let _ = parse_reply(&raw);
                let _ = is_healthcheck_reply(&raw, 7);
                let _ = body_value(&String::from_utf8_lossy(&raw));
            }

            #[test]
            fn neighbours_never_panic(text in "[0-9a-f:. a-z\n]{0,200}") {
                let _ = addresses_of(&["aa:bb".into()], &text, None, &text);
            }
        }
    }
}
