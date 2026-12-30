//! AdGuard Home's pure logic, as the ucode had it.
//!
//! From `adguardhome.uc`, `rpcd.uc` and `adguardhome-monitor`: the settings
//! MilkFlint writes and the ones
//! the DNS chain needs ([`check_settings`], [`repair_settings`]), its
//! figures shaped for the page, which interfaces the redirect covers (fw4's
//! own reading of the zones and rules), the redirect's nftables table, the
//! devices sent through the VPN and Device control's `SafeSearch` people, and
//! the health check's DNS packet and the API's HTTP replies. No I/O.

mod devices;
mod settings;

use std::fmt::Write as _;

use indexmap::IndexMap;
use milkflint_core::names;
use milkflint_core::uc::{self, Num};
use milkflint_sys::uci::{Package, UciValue};
use milkflint_sys::{uci, vpn, zones};
use serde_json::{Map, Number, Value, json};

use crate::redirect;
pub use crate::redirect::zone_devices;

use super::yaml;

pub use devices::{
    Person, VpnClientPlan, VpnDevices, addresses_of, identifies, is_vpn_client, net4, own_address,
    own_client, people, served, sorted_json, strings_of, tunnel_direct, tunnelled, uniq,
    vpn_client_name, vpn_client_upstreams, vpn_devices, vpn_plan, zone_subnets,
};
pub use settings::{
    Issue, add_user, check_settings, page_users, repair_settings, set_users, yaml_config, yq,
};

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
/// The longest pause there is, in seconds: its package's upgrade.
pub const PAUSE_MAX_S: i32 = 300;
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
/// Default cap on `/tmp/adguardhome` in MiB, matching `adguardhome.init`.
pub const QUERYLOG_MAX_MB_DEFAULT: u64 = 64;
/// One mebibyte in bytes.
const MIB: u64 = 1 << 20;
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
    let terms = (uc::plus(Some(a)), uc::plus(Some(b)));
    let whole = match terms {
        (Num::Int(first), Num::Int(second)) => first.checked_add(second),
        _ => None,
    };
    whole.map_or_else(
        || {
            let sum = Num::Double(terms.0.as_f64() + terms.1.as_f64());
            sum.to_json().unwrap_or(Value::Null)
        },
        Value::from,
    )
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
pub use milkflint_sys::uci::values as as_list;

/// `v == 'text'`: only a single value can be.
fn is(v: Option<&UciValue>, text: &str) -> bool {
    v.and_then(UciValue::as_str) == Some(text)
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

/// Cap on [`QUERYLOG_DIR`] in bytes (`adguardhome.config.querylog_max_mb`,
/// default 64 MiB; `0` disables the cap, invalid values fall back to the
/// default, matching `adguardhome.init`).
pub fn querylog_max_bytes(adguardhome: Option<&Package>) -> Option<u64> {
    let default = QUERYLOG_MAX_MB_DEFAULT.saturating_mul(MIB);
    let asked = adguardhome
        .and_then(|p| p.get("config", "querylog_max_mb"))
        .and_then(UciValue::as_str)
        .filter(|raw| names::digits(raw))
        .and_then(|raw| raw.parse::<u64>().ok());
    match asked {
        Some(0) => None,
        Some(mb) => Some(mb.checked_mul(MIB).unwrap_or(default)),
        None => Some(default),
    }
}

/// Soft byte threshold (80% of `max_bytes`) at which the monitor clears the
/// query log via AdGuard Home's API before it hits the `tmpfs` ceiling.
pub fn querylog_trim_bytes(max_bytes: u64) -> u64 {
    max_bytes.saturating_sub(max_bytes.checked_div(5).unwrap_or(0))
}

/// Whether AdGuard Home's YAML writes its query log into [`QUERYLOG_DIR`].
pub fn uses_ram_querylog(yaml_text: &str) -> bool {
    let tree = yaml::parse(yaml_text);
    yaml::value(tree.as_ref(), "querylog.dir_path")
        .as_str()
        .is_some_and(|p| p.trim_end_matches('/') == QUERYLOG_DIR)
}

/// The installed package's version, from apk's database.
pub fn package_version(db: &str) -> Option<String> {
    milkflint_sys::pkgdb::apk_version_in(db, "adguardhome")
}

/// `/VmRSS:[ \t]*([0-9]+)/` of `/proc/<pid>/status`, as a number.
pub fn vm_rss_kb(status: &str) -> Option<Value> {
    status.split("VmRSS:").skip(1).find_map(|rest| {
        let rest = rest.trim_start_matches([' ', '\t']);
        let len = rest.bytes().take_while(u8::is_ascii_digit).count();
        let kb = rest.get(..len).filter(|kb| !kb.is_empty())?;
        uc::to_number(kb).to_json()
    })
}

/// `/(^|\n)adguardvpn:[^:]*:([0-9]+):/` of `/etc/passwd`, as a number.
pub fn passwd_uid(passwd: &str, user: &str) -> Option<String> {
    let uid = passwd.split('\n').find_map(|line| {
        let mut f = line.split(':');
        let uid = f
            .next()
            .filter(|name| *name == user)
            .and_then(|_| f.nth(1))?;
        f.next().filter(|_| names::digits(uid)).map(|_| uid)
    });
    uid.and_then(|uid| uc::to_number(uid).to_json())
        .map(|v| uc::template(Some(&v)))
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
    let mut found = set_cookie
        .split('\n')
        .flat_map(|line| line.split("agh_session=").skip(1));
    found.find_map(|rest| {
        let len = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
        let hex = rest.get(..len).filter(|hex| !hex.is_empty())?;
        Some(format!("agh_session={hex}"))
    })
}

/// `/^application\/json[ \t]*(;|$)/`.
pub fn is_json_type(t: &str) -> bool {
    t.strip_prefix("application/json").is_some_and(|rest| {
        let rest = rest.trim_start_matches([' ', '\t']);
        rest.is_empty() || rest.starts_with(';')
    })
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
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| e.as_object()?.iter().next())
        .filter(|(k, v)| !k.is_empty() && (v.is_i64() || v.is_u64()))
        .take(n)
        .map(|(k, v)| json!({ "name": uc::substr(k, 0, Some(253)), "count": v }))
        .collect()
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
        "running": true,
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

/// `${a.address}/${a.mask}` for each of a list.
fn prefixes(list: Option<&Value>) -> Vec<String> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|a| {
            format!(
                "{}/{}",
                uc::template(uc::prop(Some(a), "address")),
                uc::template(uc::prop(Some(a), "mask"))
            )
        })
        .collect()
}

/// The networks whose devices it can tell apart (the inside zones'), for
/// the page.
pub fn networks(firewall: Option<&Package>, ifaces: &[Value]) -> Vec<Value> {
    let mut inside: IndexMap<String, Value> = IndexMap::new();
    for z in zones::active(firewall).filter(|z| !zones::masquerades(z)) {
        let name = uci_value(z.get("name"));
        for n in uci::as_list(z.get("network")) {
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
    text.push_str(&redirect::device_set("home", home));
    text.push_str(&redirect::device_set("intercept", intercept));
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
        text.push_str(&redirect::address_set(&format!("vpn4_{name}"), &v4, false));
        text.push_str(&redirect::address_set(&format!("vpn6_{name}"), &v6, true));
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
    if let (Some((name, mark, w)), Some(uid)) = (served, vpn_uid) {
        text.push_str("\tchain vpn_out {\n");
        text.push_str("\t\ttype route hook output priority mangle; policy accept;\n");
        text.push_str("\t\tfib daddr type local return\n");
        // WireGuard's outer UDP packet can retain the proxy socket's
        // owner. Marking it again routes the transport back into itself.
        if let Some(port @ 1..=65535) = w.get("wg_port").and_then(Value::as_u64) {
            writeln!(text, "\t\tudp sport {port} counter return").unwrap_or(());
        }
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
    for (name, v) in lines.filter_map(|l| l.split_once(':')) {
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
    line.strip_prefix("HTTP/")
        .and_then(|rest| rest.split_once(' '))
        .filter(|(version, _)| digits_dots(version))
        .and_then(|(_, rest)| {
            let len = rest.bytes().take_while(u8::is_ascii_digit).count();
            rest.get(..len)?.parse().ok()
        })
        .unwrap_or(0)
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
        let t = set_users(text, Some("me"), Some("H"), "A").unwrap();
        assert_eq!(
            t,
            "http:\n  address: a\n  session_ttl: 720h\nusers:\n  - name: \"me\"\n    password: \"H\"\n  - name: \"milkflint\"\n    password: \"A\"\ndns:\n  port: 3053\n"
        );
        let t = add_user(text, "milkflint", "B").unwrap();
        assert!(t.contains("users:\n  - name: \"old\"\n    password: \"p\"\n  - name: \"milkflint\"\n    password: \"B\"\ndns:"));
        // no users key: added at the end of the file's map
        let t = set_users("dns:\n  port: 1\n", None, None, "A").unwrap();
        assert_eq!(
            t,
            "dns:\n  port: 1\nusers:\n  - name: \"milkflint\"\n    password: \"A\"\n"
        );
        // partially parsed file with missing users key: refuses to splice mid-file
        let partial = "http:\n  address: a\n- unexpected\nusers:\n  - name: old\n    password: p\n";
        assert_eq!(set_users(partial, Some("me"), Some("H"), "A"), None);
        assert_eq!(add_user(partial, "milkflint", "B"), None);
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
    fn ruleset_as_the_monitor_writes_it() {
        let r = ruleset(&["br-lan".into()], &[], None, None);
        assert!(r.starts_with("table inet milkflint_adguardhome\ndelete table inet milkflint_adguardhome\ntable inet milkflint_adguardhome {\n\tset home {\n\t\ttype ifname\n\t\telements = { \"br-lan\" }\n\t}\n\tset intercept {\n\t\ttype ifname\n\t}\n"));
        assert!(!r.contains("vpn_guard"));
        let v = json!({ "wg_out": {
            "state": "tunnel", "mark": "0x10000000", "source": "router",
            "ids": ["192.168.1.0/24", "fd00::/64"], "wg_port": 42918
        } });
        let r = ruleset(&[], &[], Some(&v), Some("854"));
        assert!(!r.contains("auto-merge"));
        assert!(r.contains("\tset vpn4_wg_out {\n\t\ttype ipv4_addr\n\t\tflags interval\n\t\telements = { 192.168.1.0/24 }\n\t}\n"));
        // Overlapping and adjacent VPN client entries coalesce in Rust without auto-merge.
        let overlap = json!({ "wg_out": {
            "state": "tunnel", "mark": "0x10000000", "source": "router",
            "ids": ["192.168.1.7", "192.168.1.0/24", "192.168.2.0/24", "fd00::1", "fd00::/64"]
        } });
        let ro = ruleset(&[], &[], Some(&overlap), Some("854"));
        assert!(!ro.contains("auto-merge"));
        assert!(r.contains("udp sport 42918 counter return\n\t\tmeta skuid 854 meta mark set"));
        assert!(!ro.contains("udp sport"));
        assert!(ro.contains("elements = { 192.168.1.0-192.168.2.255 }"));
        assert!(ro.contains("elements = { fd00::/64 }"));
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
                guests: vec!["guest".into()],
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
                          "skip": ["192.168.1.7", "192.168.1.20", "192.168.1.21", "192.168.8.20", "192.168.9.20", "fd00:8::20"] },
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
            "an address wg_out has first stays its; theirs stay theirs; one left \
             out is only on the tunnel's own networks"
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
        assert_eq!(d.guests, ["guest"]);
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
        // a fixed address on each network: the client has them all; a section
        // LuCI shared between two MACs in one value gives its address to both
        let dhcp = pkg(
            "dhcp",
            "config host\n\tlist mac '02:00:00:00:00:05'\n\toption ip '192.168.1.20'\n\
             config host\n\tlist mac '02:00:00:00:00:05'\n\toption ip '192.168.9.20'\n\
             config host\n\toption mac '02:00:00:00:00:06 02:00:00:00:00:05'\n\toption ip '10.20.0.20'\n\
             config host\n\tlist mac '02:00:00:00:00:07'\n\toption ip '192.168.1.30'\n\
             config host\n\tlist mac '02:00:00:00:00:05'\n\toption ip 'ignore'\n",
        );
        assert_eq!(
            addresses_of(&["02:00:00:00:00:05".into()], "", Some(&dhcp), ""),
            vec![
                "10.20.0.20".to_owned(),
                "192.168.1.20".to_owned(),
                "192.168.9.20".to_owned()
            ]
        );
        assert_eq!(
            addresses_of(&["02:00:00:00:00:06".into()], "", Some(&dhcp), ""),
            vec!["10.20.0.20".to_owned()]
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

    #[test]
    fn querylog_cap_parsing_and_thresholds() {
        let mib = 1_u64 << 20;
        // Missing config or option defaults to 64 MiB
        assert_eq!(querylog_max_bytes(None), Some(64 * mib));
        let empty = pkg(
            "adguardhome",
            "config adguardhome 'config'\n\toption enabled '1'\n",
        );
        assert_eq!(querylog_max_bytes(Some(&empty)), Some(64 * mib));
        // Explicit 0 disables the cap
        let off = pkg(
            "adguardhome",
            "config adguardhome 'config'\n\toption querylog_max_mb '0'\n",
        );
        assert_eq!(querylog_max_bytes(Some(&off)), None);
        let off_zeros = pkg(
            "adguardhome",
            "config adguardhome 'config'\n\toption querylog_max_mb '00'\n",
        );
        assert_eq!(querylog_max_bytes(Some(&off_zeros)), None);
        // Custom positive values
        let custom = pkg(
            "adguardhome",
            "config adguardhome 'config'\n\toption querylog_max_mb '128'\n",
        );
        assert_eq!(querylog_max_bytes(Some(&custom)), Some(128 * mib));
        // Invalid values fall back to default
        for bad in ["-5", "abc", "", "64M"] {
            let p = pkg(
                "adguardhome",
                &format!("config adguardhome 'config'\n\toption querylog_max_mb '{bad}'\n"),
            );
            assert_eq!(querylog_max_bytes(Some(&p)), Some(64 * mib));
        }
        // Soft trim threshold is 80% of cap
        assert_eq!(querylog_trim_bytes(64 * mib), 64 * mib - (64 * mib) / 5);
        assert_eq!(querylog_trim_bytes(mib), mib - mib / 5);
        assert_eq!(querylog_trim_bytes(0), 0);
        // Only trim when querylog.dir_path points to /tmp/adguardhome
        assert!(uses_ram_querylog(
            "querylog:\n  dir_path: /tmp/adguardhome\n"
        ));
        assert!(uses_ram_querylog(
            "querylog:\n  dir_path: \"/tmp/adguardhome/\"\n"
        ));
        assert!(!uses_ram_querylog("querylog:\n  dir_path: \"\"\n"));
        assert!(!uses_ram_querylog(
            "querylog:\n  dir_path: /mnt/usb/adguardhome\n"
        ));
        assert!(!uses_ram_querylog("dns:\n  port: 3053\n"));
    }

    /// What the page says of settings changed in its web interface, each
    /// put back by a repair.
    #[test]
    fn each_changed_setting_is_found_and_put_back() {
        let ours = yaml_config(None, None, "$2b$10$x", "192.168.1.1:3000");
        for (from, to, key) in [
            (
                "  fallback_dns: []",
                "  fallback_dns: 9.9.9.9",
                "dns.bootstrap_dns",
            ),
            (
                "  fallback_dns: []",
                "  fallback_dns:\n    a: 1",
                "dns.bootstrap_dns",
            ),
            (
                "use_private_ptr_resolvers: true",
                "use_private_ptr_resolvers: false",
                "dns.local_ptr_upstreams",
            ),
            (
                "dhcp:\n",
                "tls:\n  enabled: true\n  port_https: 443\ndhcp:\n",
                "tls.port_https",
            ),
        ] {
            let text = ours.replace(from, to);
            assert_ne!(text, ours);
            let issues = check_settings(yaml::parse(&text).as_ref(), "192.168.1.1:3000", true);
            let keys: Vec<_> = issues.iter().map(|i| i.key).collect();
            assert_eq!(keys, [key], "{to}");
            let fixed = repair_settings(&text, &issues, None);
            let left = check_settings(yaml::parse(&fixed).as_ref(), "192.168.1.1:3000", true);
            assert_eq!(left, Vec::<Issue>::new(), "{fixed}");
        }
        // another port for its HTTPS is its owner's choice
        let https = "tls:\n  enabled: true\n  port_https: 8443\ndhcp:\n";
        let text = ours.replace("dhcp:\n", https);
        let issues = check_settings(yaml::parse(&text).as_ref(), "192.168.1.1:3000", true);
        assert_eq!(issues, Vec::<Issue>::new());
        // a router login that is off, and accounts that aren't a list
        let text = ours.replace(
            "users:\n  - name: \"milkflint\"\n    password: \"$2b$10$x\"\n",
            "users: none\n",
        );
        let issues = check_settings(yaml::parse(&text).as_ref(), "192.168.1.1:3000", false);
        let keys: Vec<_> = issues.iter().map(|i| (i.key, i.breaks)).collect();
        assert_eq!(keys, [("users.api", false), ("users", true)]);
    }

    #[test]
    fn values_as_ucode_compares_and_adds_them() {
        for (a, b, same) in [
            (json!(null), json!(null), true),
            (json!(null), json!(false), false),
            (json!([]), json!([]), false),
            (json!(true), json!(1), true),
            (json!("1"), json!(true), true),
            (json!("0"), json!(false), true),
            (json!("x"), json!(0), false),
            (json!(true), json!(false), false),
        ] {
            assert_eq!(loose_eq(&a, &b), same, "{a} {b}");
        }
        let most = i64::MAX;
        assert_eq!(
            uc_add(&json!(most), &json!(1)),
            json!(9.223_372_036_854_776e18)
        );
        assert_eq!(uc_add(&json!([1]), &json!(1)), Value::Null);
    }

    #[test]
    fn what_other_files_say() {
        let lan = |ip: &str| {
            let net = pkg("network", &format!("config interface 'lan'\n{ip}"));
            web_address(Some(&net))
        };
        assert_eq!(
            lan("\tlist ipaddr '10.1.0.1/16'\n\tlist ipaddr '10.2.0.1/16'\n"),
            "10.1.0.1:3000"
        );
        assert_eq!(lan("\toption ipaddr '10.3.0.1'\n"), "10.3.0.1:3000");
        assert_eq!(lan("\toption proto 'dhcp'\n"), "192.168.1.1:3000");
        // a figure without digits, and a program without one
        assert_eq!(vm_rss_kb("VmRSS: \nVmRSS:\t12 kB\n"), Some(json!(12)));
        assert_eq!(vm_rss_kb("Name:\tkthreadd\n"), None);
        for passwd in [
            "",
            "adguardvpn:x:854\n",
            "adguardvpn:x:none:1:\n",
            "xadguardvpn:x:1:1:\n",
        ] {
            assert_eq!(passwd_uid(passwd, "adguardvpn"), None, "{passwd}");
        }
        assert_eq!(set_cookie_session("a=1; Path=/"), None);
        assert_eq!(status_of("ICY 200 OK"), 0);
        assert_eq!(status_of("HTTP/ 200"), 0);
        assert_eq!(status_of("HTTP/1.0 OK"), 0);
        let odd = parse_reply(b"HTTP/1.0 204 -\r\nno colon\r\nA: b\r\n\r\n").unwrap();
        assert_eq!((odd.status, odd.headers.len()), (204, 1));
        assert_eq!(own_address("192.168.1.1:3000"), Some("192.168.1.1"));
        for theirs in ["192.168.1.1", "192.168.1.1:80", "[fd00::1]:3000", ":3000"] {
            assert_eq!(own_address(theirs), None);
        }
        assert!(!own_client(None) && !own_client(Some(&json!(5))));
    }

    /// The inside networks it can tell devices of, and a zone's subnets:
    /// only those that are up.
    #[test]
    fn networks_that_are_up() {
        let fw = pkg(
            "firewall",
            "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\tlist network 'iot'\n\
             config zone\n\toption name 'old'\n\toption enabled '0'\n\tlist network 'old'\n\
             config zone\n\toption name 'wan'\n\toption masq '1'\n\tlist network 'wan'\n\
             config zone\n\toption name 'modem'\n\toption masq6 'yes'\n\tlist network 'modem'\n",
        );
        let iface = |name: &str, up: bool, last: u8| {
            json!({ "interface": name, "up": up,
                "ipv4-address": [ { "address": format!("10.0.{last}.1"), "mask": 24 }, { "address": "bad", "mask": 24 } ],
                "ipv6-prefix-assignment": [ { "address": format!("fd00:{last}::"), "mask": 64 } ] })
        };
        let ifaces = [
            json!({ "up": true }),
            iface("lan", true, 1),
            iface("iot", false, 2),
            iface("old", true, 3),
            iface("wan", true, 4),
            iface("modem", true, 5),
        ];
        let seen = networks(Some(&fw), &ifaces);
        let names: Vec<_> = seen.iter().map(|n| &n["interface"]).collect();
        assert_eq!(names, ["lan"]);
        assert_eq!(seen[0]["ipv6"], json!(["fd00:1::/64"]));
        assert_eq!(
            zone_subnets(Some(&fw), "lan", &ifaces),
            ["10.0.1.0/24", "fd00:1::/64"]
        );
    }

    /// As its `findByIP` does (`internal/client/index.go`): `netip.Addr`
    /// against `netip.Addr`, or `netip.Prefix.Contains`.
    #[test]
    fn a_client_has_its_addresses_and_those_in_its_networks() {
        for (id, ip) in [
            ("192.168.1.7", "192.168.1.7"),
            ("192.168.1.0/24", "192.168.1.77"),
            ("192.168.1.9/24", "192.168.1.77"),
            ("0.0.0.0/0", "192.0.2.1"),
            ("192.168.1.7/32", "192.168.1.7"),
            ("fd00::1", "fd00::1"),
            ("FD00:0:0::1", "fd00::1"),
            ("fd00:1::/64", "fd00:1::ffff:0:1"),
            ("FD00:1:0:0::/64", "fd00:1::1"),
            ("2001:db8::/29", "2001:dbf::1"),
            ("::/0", "2001:db8::1"),
        ] {
            assert!(identifies(id, ip), "{ip} is {id}'s");
        }
        for (id, ip) in [
            ("192.168.1.7", "192.168.1.8"),
            ("192.168.1.0/24", "192.168.2.1"),
            ("192.168.1.0/33", "192.168.1.1"),
            ("192.168.1.0/x", "192.168.1.0"),
            ("fd00:1::/64", "fd00::11"),
            ("fd00:1::/64", "fd00:1:0:1::1"),
            ("fd00:1::/129", "fd00:1::"),
            ("::/0", "192.0.2.1"),
            ("0.0.0.0/0", "fd00::1"),
            ("02:00:00:00:00:01", "192.168.1.1"),
            ("192.168.1.0/24", "laptop"),
        ] {
            assert!(!identifies(id, ip), "{ip} isn't {id}'s");
        }
    }

    /// Rules that mark no one zone's devices are for no device.
    #[test]
    fn a_tunnel_for_no_one() {
        let net = "config interface 'wg_out'\n\toption proto 'wireguard'\n";
        for src in ["", "\tlist src 'lan'\n"] {
            let fw = format!("config rule 'wg_out_mark_lan'\n{src}\toption target 'MARK'\n");
            let c = vpn_cfg(net, &fw, "");
            assert_eq!(vpn_devices(&c, &c.tunnel("wg_out").unwrap()), None);
        }
    }

    #[test]
    fn neighbours_that_are_not_devices() {
        let mac = "aa:bb:cc:dd:ee:ff";
        let neigh = format!(
            "192.168.1.5 dev br-lan  FAILED\nx dev br-lan lladdr {mac} STALE\n\
             fe80::1 dev br-lan lladdr {mac} STALE\n192.168.1.6 dev br-lan lladdr {mac} STALE\n"
        );
        let of = |mac: &str| addresses_of(&[mac.to_owned()], "", None, &neigh);
        assert_eq!(of(mac), ["192.168.1.6"]);
        let none = format!("192.168.1.7 dev br-lan lladdr 00:00:00:00:00:00 NOARP\n{neigh}");
        let zero = "00:00:00:00:00:00".to_owned();
        assert_eq!(addresses_of(&[zero], "", None, &none), Vec::<String>::new());
    }

    #[test]
    fn people_without_devices_are_left_out() {
        let mf = pkg(
            "milkflint",
            "config person 'devctl_aaaa'\n\toption safesearch '1'\n\
             config person 'devctl_bbbb'\n\toption safesearch '0'\n\tlist device '02:00:00:00:00:01'\n",
        );
        assert_eq!(people(Some(&mf)), Vec::<Person>::new());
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
