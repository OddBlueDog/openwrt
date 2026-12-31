//! What the keeper asks of every line of the system log.
//!
//! The ucode keeper matched each line against POSIX patterns (and its
//! `log-lines.uc` replaced the busiest ones with string functions). Here
//! every one is plain byte code that says exactly what its pattern said:
//! each function names the pattern, and the tests check them against the
//! answers ucode's own regex engine gave (`line-cases.json`, and
//! end-to-end log-reader cases). A line is
//! bytes, as logread writes it: a pattern's `.` was a byte too.

use memchr::memmem;

/// Where `needle` first is in `hay`.
pub fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    memmem::find(hay, needle)
}

/// Whether `needle` is in `hay`.
pub fn has(hay: &[u8], needle: &[u8]) -> bool {
    memmem::find(hay, needle).is_some()
}

/// One or more of `set`'s bytes and nothing else.
fn only(s: &[u8], set: impl Fn(u8) -> bool) -> bool {
    !s.is_empty() && s.iter().all(|&b| set(b))
}

fn digits(s: &[u8]) -> bool {
    only(s, |b| b.is_ascii_digit())
}

/// `s` from `at`, empty past its end.
fn from(s: &[u8], at: usize) -> &[u8] {
    s.get(at..).unwrap_or_default()
}

/// The length of the run of `set`'s bytes at the start of `s`.
fn run(s: &[u8], set: impl Fn(u8) -> bool) -> usize {
    s.iter().position(|&b| !set(b)).unwrap_or(s.len())
}

/// A line of `logread -t`: `<ctime> [<epoch>.<ms>] <rest>`, as
/// `/^(.{24}) \[([0-9]+)\.([0-9]+)\] (.*)$/` took it apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamped<'a> {
    /// The time as text (24 bytes).
    pub ctime: &'a [u8],
    /// The epoch seconds' digits.
    pub secs: &'a [u8],
    /// The fraction's digits (milliseconds).
    pub frac: &'a [u8],
    /// `<facility.level> <tag>: <message>`.
    pub rest: &'a [u8],
}

/// [`Stamped`], or `None` for any other line.
pub fn stamped(line: &[u8]) -> Option<Stamped<'_>> {
    let ctime = line.get(..24)?;
    let after = from(line, 24).strip_prefix(b" [")?;
    let n = run(after, |b| b.is_ascii_digit());
    let (secs, after) = after.split_at_checked(n)?;
    let after = after.strip_prefix(b".")?;
    let m = run(after, |b| b.is_ascii_digit());
    let (frac, after) = after.split_at_checked(m)?;
    let rest = after.strip_prefix(b"] ")?;
    (n > 0 && m > 0).then_some(Stamped {
        ctime,
        secs,
        frac,
        rest,
    })
}

/// A line's level, tag and message, `daemon.info dnsmasq[123]: ...`, as
/// `/^[a-z0-9]+\.([a-z]+) ([^:\[ ]+)(\[[0-9]+\])?: (.*)$/` took it apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tagged<'a> {
    /// `info`.
    pub level: &'a [u8],
    /// `dnsmasq`.
    pub tag: &'a [u8],
    /// What it said.
    pub msg: &'a [u8],
}

/// [`Tagged`], or `None` for any other line.
pub fn tagged(rest: &[u8]) -> Option<Tagged<'_>> {
    let fac = run(rest, |b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let after = from(rest, fac).strip_prefix(b".").filter(|_| fac > 0)?;
    let lv = run(after, |b| b.is_ascii_lowercase());
    let (level, after) = after.split_at_checked(lv)?;
    let after = after.strip_prefix(b" ").filter(|_| lv > 0)?;
    let tg = run(after, |b| b != b':' && b != b'[' && b != b' ');
    let (tag, mut after) = after.split_at_checked(tg)?;
    if tg == 0 {
        return None;
    }
    if let Some(pid) = after.strip_prefix(b"[") {
        let d = run(pid, |b| b.is_ascii_digit());
        after = from(pid, d).strip_prefix(b"]").filter(|_| d > 0)?;
    }
    let msg = after.strip_prefix(b": ")?;
    Some(Tagged { level, tag, msg })
}

/// dnsmasq's `log-queries=extra` line, `<n> <client>/<port> <what> <name>
/// [is|to|from <more>]`, as
/// `/^([0-9]+) ([^ \/]+)\/[0-9]+ ([^ ]+) ([^ ]+)( (is|to|from) (.*))?$/`
/// took it apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lookup<'a> {
    /// The lookup's number.
    pub id: &'a [u8],
    /// The device's address.
    pub client: &'a [u8],
    /// `query[A]`, `forwarded`, `reply`, `cached`, ...
    pub what: &'a [u8],
    /// The name.
    pub name: &'a [u8],
    /// `is`, `to`, `from`: `None` on a line that ends at the name.
    pub word: Option<&'a [u8]>,
    /// After the word.
    pub more: Option<&'a [u8]>,
}

/// [`Lookup`], or `None` for any other line.
pub fn lookup(msg: &[u8]) -> Option<Lookup<'_>> {
    // the first five spaces: the fields as split(msg, ' ') gives them
    let mut sp = [0_usize; 5];
    let mut n = 0;
    for (i, _) in msg.iter().enumerate().filter(|(_, b)| **b == b' ') {
        if let Some(slot) = sp.get_mut(n) {
            *slot = i;
        }
        n = n.saturating_add(1);
        if n == 5 {
            break;
        }
    }
    if n < 3 {
        return None;
    }
    let [s0, s1, s2, s3, s4] = sp;
    let field = |a: usize, b: usize| msg.get(a..b).unwrap_or_default();
    let id = field(0, s0);
    let f1 = field(s0.saturating_add(1), s1);
    let what = field(s1.saturating_add(1), s2);
    let name_end = if n == 3 { msg.len() } else { s3 };
    let name = field(s2.saturating_add(1), name_end);
    if !digits(id) || what.is_empty() || name.is_empty() {
        return None;
    }
    let slash = f1.iter().position(|&b| b == b'/')?;
    if slash < 1 || !digits(from(f1, slash.saturating_add(1))) {
        return None;
    }
    let client = f1.get(..slash)?;
    let mut out = Lookup {
        id,
        client,
        what,
        name,
        word: None,
        more: None,
    };
    if n == 3 {
        return Some(out);
    }
    if n < 5 {
        return None;
    }
    let word = field(s3.saturating_add(1), s4);
    if !matches!(word, b"is" | b"to" | b"from") {
        return None;
    }
    out.word = Some(word);
    out.more = Some(from(msg, s4.saturating_add(1)));
    Some(out)
}

/// A lookup line's `<what>` when it's the question, `query[AAAA]`: its type
/// (`/^query\[([A-Za-z0-9]+)\]$/`).
pub fn query_type(what: &[u8]) -> Option<&[u8]> {
    let inner = what.strip_prefix(b"query[")?.strip_suffix(b"]")?;
    only(inner, |b| b.is_ascii_alphanumeric()).then_some(inner)
}

/// An answer that says dnsmasq couldn't ask its servers, or that they
/// failed (`/^(REFUSED|SERVFAIL)/`).
pub fn failed_answer(more: &[u8]) -> bool {
    more.starts_with(b"REFUSED") || more.starts_with(b"SERVFAIL")
}

/// A tag of the Wi-Fi daemons, whose every line is a Wi-Fi line
/// (`/^(hostapd|wpa_supplicant|milkflint-wifi|milkflint-tuning)/`).
pub fn wifi_daemon(tag: &[u8]) -> bool {
    tag.starts_with(b"hostapd")
        || tag.starts_with(b"wpa_supplicant")
        || tag.starts_with(b"milkflint-wifi")
        || tag.starts_with(b"milkflint-tuning")
}

/// What the driver said (`fw_trouble`'s pattern) at `k`, the end of the
/// longest alternative that matches there.
fn trouble_end(s: &[u8], k: usize) -> Option<usize> {
    let at = from(s, k);
    let mut best: Option<usize> = None;
    let mut take = |len: usize| best = Some(best.map_or(len, |b| b.max(len)));
    // Message [0-9a-f]+ \(seq [0-9]+\) timeout
    if let Some(r) = at.strip_prefix(b"Message ") {
        let h = run(r, |b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        let r2 = from(r, h).strip_prefix(b" (seq ").filter(|_| h > 0);
        if let Some(r2) = r2 {
            let d = run(r2, |b| b.is_ascii_digit());
            if d > 0 && from(r2, d).starts_with(b") timeout") {
                take(
                    8_usize
                        .saturating_add(h)
                        .saturating_add(6)
                        .saturating_add(d)
                        .saturating_add(9),
                );
            }
        }
    }
    // .*firmware crash: to its last occurrence
    if let Some(i) = memmem::rfind(at, b"firmware crash") {
        take(i.saturating_add(14));
    }
    for lit in [&b"L1 SER"[..], b"chip full reset"] {
        if at.starts_with(lit) {
            take(lit.len());
        }
    }
    // band[0-9]: PLE error
    if let Some(r) = at.strip_prefix(b"band")
        && r.first().is_some_and(u8::is_ascii_digit)
        && from(r, 1).starts_with(b": PLE error")
    {
        take(16);
    }
    best.map(|len| k.saturating_add(len))
}

/// The driver's and mac80211's lines when the Wi-Fi firmware stops
/// answering or the chip is being reset.
///
/// (the match, its first group: what the driver said) of
/// `/mt7915e [^ ]+: (Message [0-9a-f]+ \(seq [0-9]+\) timeout|.*firmware
/// crash|L1 SER|chip full reset|band[0-9]: PLE error)|Hardware restart was
/// requested/`, leftmost and then longest, as POSIX matches.
pub fn fw_trouble(rest: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    const RESTART: &[u8] = b"Hardware restart was requested";
    let restart = find(rest, RESTART);
    let mut driver = None;
    for i in memmem::find_iter(rest, b"mt7915e ") {
        if restart.is_some_and(|r| r < i) {
            break;
        }
        // [^ ]+: then a space: the run of non-spaces must end in ':'
        let dev_from = i.saturating_add(8);
        let r = run(from(rest, dev_from), |b| b != b' ');
        let dev_end = dev_from.saturating_add(r);
        if r < 2
            || rest.get(dev_end.saturating_sub(1)) != Some(&b':')
            || rest.get(dev_end) != Some(&b' ')
        {
            continue;
        }
        let k = dev_end.saturating_add(1);
        if let Some(end) = trouble_end(rest, k) {
            driver = Some((i, k, end));
            break;
        }
    }
    match (driver, restart) {
        (Some((i, k, end)), r) if r.is_none_or(|r| i < r) => {
            Some((rest.get(i..end)?, Some(rest.get(k..end)?)))
        }
        (_, Some(r)) => Some((rest.get(r..r.saturating_add(RESTART.len()))?, None)),
        _ => None,
    }
}

/// What the kernel says of a packet banIP dropped or refused, with its time
/// in front or without (`/^(\[ *[0-9.]+\] )?banIP\//`).
fn banip_packet(msg: &[u8]) -> bool {
    let Some(t) = msg.strip_prefix(b"[") else {
        return msg.starts_with(b"banIP/");
    };
    let t = from(t, run(t, |b| b == b' '));
    let d = run(t, |b| b.is_ascii_digit() || b == b'.');
    d > 0 && from(t, d).starts_with(b"] banIP/")
}

/// The kernel's line for a packet banIP dropped or refused
/// (`/^kern\.[a-z]+ kernel: (\[ *[0-9.]+\] )?banIP\//`).
pub fn banip_drop(rest: &[u8]) -> bool {
    if !has(rest, b"banIP/") {
        return false;
    }
    let Some(r) = rest.strip_prefix(b"kern.") else {
        return false;
    };
    let lv = run(r, |b| b.is_ascii_lowercase());
    lv > 0
        && from(r, lv)
            .strip_prefix(b" kernel: ")
            .is_some_and(banip_packet)
}

/// A line about banIP's work, as logread, the saved system log or dmesg has
/// it: a packet it dropped or refused, or its own (`banIP-1.9.2[77]: ...`).
/// Another program's that only names banIP isn't one.
pub fn banip_line(line: &[u8]) -> bool {
    if !has(line, b"banIP") {
        return false;
    }
    // after "Thu Dec 31 12:00:00 2026 "
    let rest = from(line, 25);
    banip_packet(line)
        || banip_drop(rest)
        || tagged(rest).is_some_and(|t| t.tag.starts_with(b"banIP-"))
}

/// An ASCII letter in either case.
const fn lower(b: u8) -> u8 {
    b.to_ascii_lowercase()
}

/// `s` starts with `lit` (lower case), in either case.
fn starts_ci(s: &[u8], lit: &[u8]) -> bool {
    s.len() >= lit.len() && s.iter().zip(lit).all(|(a, b)| lower(*a) == *b)
}

/// The kernel's Wi-Fi lines, in either case.
///
/// The driver, mac80211, the radios, hostapd, and the Ethernet driver's
/// Wireless Ethernet Dispatch (its device, "15010000.wed:", or its name):
/// `/mt79|mt76|ieee80211|cfg80211|mac80211|phy[0-9]|wlan|-ap[0-9]|hostapd|wifi|mtk_wed|[0-9a-f]\.wed[: ]|wed[0-9]/i`.
pub fn wifi_kernel(msg: &[u8]) -> bool {
    let digit_at = |i: usize| msg.get(i).is_some_and(u8::is_ascii_digit);
    for (i, &b) in msg.iter().enumerate() {
        let s = from(msg, i);
        let hit = match lower(b) {
            b'm' => {
                starts_ci(s, b"mt79")
                    || starts_ci(s, b"mt76")
                    || starts_ci(s, b"mac80211")
                    || starts_ci(s, b"mtk_wed")
            }
            b'i' => starts_ci(s, b"ieee80211"),
            b'p' => starts_ci(s, b"phy") && digit_at(i.saturating_add(3)),
            b'w' => {
                starts_ci(s, b"wlan")
                    || starts_ci(s, b"wifi")
                    || (starts_ci(s, b"wed") && digit_at(i.saturating_add(3)))
            }
            b'-' => starts_ci(s, b"-ap") && digit_at(i.saturating_add(3)),
            b'h' => starts_ci(s, b"hostapd"),
            _ => false,
        } || (b.is_ascii_hexdigit()
            && starts_ci(from(s, 1), b".wed")
            && matches!(s.get(5), Some(b':' | b' ')))
            || (lower(b) == b'c' && starts_ci(s, b"cfg80211"));
        if hit {
            return true;
        }
    }
    false
}

/// A kernel warning's or oops's first line
/// (`/cut here|WARNING:|BUG:|Oops|Unable to handle/`).
pub fn kernel_warning(msg: &[u8]) -> bool {
    has(msg, b"cut here")
        || has(msg, b"WARNING:")
        || has(msg, b"BUG:")
        || has(msg, b"Oops")
        || has(msg, b"Unable to handle")
}

/// `lit` followed by a digit somewhere in `s` (`lit[0-9]`).
fn then_digit(s: &[u8], lit: &[u8]) -> bool {
    memmem::find_iter(s, lit).any(|i| {
        s.get(i.saturating_add(lit.len()))
            .is_some_and(u8::is_ascii_digit)
    })
}

/// netifd's lines about the radios
/// (`/radio[0-9]|[Ww]ireless|phy[0-9]|-ap[0-9]/`).
pub fn netifd_wifi(msg: &[u8]) -> bool {
    then_digit(msg, b"radio")
        || has(msg, b"Wireless")
        || has(msg, b"wireless")
        || then_digit(msg, b"phy")
        || then_digit(msg, b"-ap")
}

/// The system log's Wi-Fi lines, and a kernel warning's whole dump (the
/// stack says whose): its state is how much of a dump is left.
#[derive(Debug, Clone, Copy, Default)]
pub struct WifiLines {
    trace: u32,
}

impl WifiLines {
    /// Whether a line (its tag and message) is a Wi-Fi line.
    pub fn is_wifi(&mut self, tag: &[u8], msg: &[u8]) -> bool {
        if tag == b"kernel" {
            if kernel_warning(msg) {
                self.trace = 80;
                return true;
            }
            if self.trace > 0 {
                self.trace = if has(msg, b"end trace") {
                    0
                } else {
                    self.trace.saturating_sub(1)
                };
                return true;
            }
            return wifi_kernel(msg);
        }
        // what our link measurement requests make hostapd say: the replies
        // go to its ubus subscribers, not its own request
        if tag == b"hostapd" && msg.starts_with(b"Unexpected Link measurement report") {
            return false;
        }
        if wifi_daemon(tag) {
            return true;
        }
        tag == b"netifd" && netifd_wifi(msg)
    }
}

/// `Instance <name>` somewhere, for one of `names`.
fn instance_of(msg: &[u8], names: &[&[u8]]) -> bool {
    memmem::find_iter(msg, b"Instance ").any(|i| {
        let s = from(msg, i.saturating_add(9));
        names.iter().any(|n| s.starts_with(n))
    })
}

/// System log lines the debug counters copy, highlighted: services starting
/// again, the WAN going down or up, the WAN port's link.
pub fn notable(tag: &[u8], msg: &[u8], wan: &[u8]) -> bool {
    match tag {
        // /crash loop|Instance (network|wpad|hostapd|dnsmasq|dnsproxy|adguardhome)/
        b"procd" => {
            has(msg, b"crash loop")
                || instance_of(
                    msg,
                    &[
                        b"network",
                        b"wpad",
                        b"hostapd",
                        b"dnsmasq",
                        b"dnsproxy",
                        b"adguardhome",
                    ],
                )
        }
        b"AdGuardHome" => has(msg, b"[info] starting adguard home"),
        // MilkFlint's monitor: lookups sent to AdGuard Home, or round it
        b"milkflint-adguardhome" => true,
        // /Interface 'wan6?' /
        b"netifd" => has(msg, b"Interface 'wan' ") || has(msg, b"Interface 'wan6' "),
        b"kernel" => memmem::find_iter(msg, wan)
            .any(|i| from(msg, i.saturating_add(wan.len())).starts_with(b": Link is")),
        b"dnsmasq" => msg.starts_with(b"started, version"),
        b"dnsproxy" => has(msg, b"dnsproxy starting"),
        b"hostapd" => has(msg, b"AP-DISABLED") || has(msg, b"AP-ENABLED"),
        _ => false,
    }
}

/// The DNS services' own lines the DNS log copies.
///
/// dnsproxy's errors and warnings and starts, dnsmasq's warnings and
/// restarts, AdGuard Home's errors, warnings and starts and MilkFlint's
/// monitor of it, procd restarting any.
pub fn dns_service(level: &[u8], tag: &[u8], msg: &[u8]) -> bool {
    match tag {
        // / (ERROR|WARN) |starting dns proxy server/
        b"dnsproxy" => {
            has(msg, b" ERROR ") || has(msg, b" WARN ") || has(msg, b"starting dns proxy server")
        }
        // level warn or err, or /^(started, version|exiting on receipt)/
        b"dnsmasq" => {
            level == b"warn"
                || level == b"err"
                || msg.starts_with(b"started, version")
                || msg.starts_with(b"exiting on receipt")
        }
        // /\] \[(error|warn|warning)\] |\[info\] starting adguard home/
        b"AdGuardHome" => {
            has(msg, b"] [error] ")
                || has(msg, b"] [warn] ")
                || has(msg, b"] [warning] ")
                || has(msg, b"[info] starting adguard home")
        }
        b"milkflint-adguardhome" => true,
        // /(Instance|crash loop).*(dnsmasq|dnsproxy|adguardhome)/
        b"procd" => {
            let ends = [
                find(msg, b"Instance").map(|i| i.saturating_add(8)),
                find(msg, b"crash loop").map(|i| i.saturating_add(10)),
            ];
            ends.into_iter().flatten().min().is_some_and(|end| {
                let s = from(msg, end);
                has(s, b"dnsmasq") || has(s, b"dnsproxy") || has(s, b"adguardhome")
            })
        }
        _ => false,
    }
}

/// A line with the DNS log on that dnsmasq wrote for a lookup, as `grep -v
/// -E ' dnsmasq\[[0-9]+\]: [0-9]+ [^ ]+/[0-9]+ '` left them out of the
/// system log's reads.
pub fn dnsmasq_lookup_line(line: &[u8]) -> bool {
    memmem::find_iter(line, b" dnsmasq[").any(|i| {
        let s = from(line, i.saturating_add(9));
        let d = run(s, |b| b.is_ascii_digit());
        let Some(s) = from(s, d).strip_prefix(b"]: ").filter(|_| d > 0) else {
            return false;
        };
        let n = run(s, |b| b.is_ascii_digit());
        let Some(s) = from(s, n).strip_prefix(b" ").filter(|_| n > 0) else {
            return false;
        };
        // [^ ]+/[0-9]+ then a space: the token ends in /digits after
        // something
        let t = run(s, |b| b != b' ');
        if s.get(t) != Some(&b' ') {
            return false;
        }
        let token = s.get(..t).unwrap_or_default();
        token
            .iter()
            .rposition(|&b| b == b'/')
            .is_some_and(|slash| slash >= 1 && digits(from(token, slash.saturating_add(1))))
    })
}

/// A radar log line without the epoch that's only there for radar-log's
/// own restarts: `replace(l, /^(.{24}) \[[0-9]+\.[0-9]+\]/, '$1')`.
pub fn without_epoch(line: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let cut = || -> Option<Vec<u8>> {
        let head = line.get(..24)?;
        let r = from(line, 24).strip_prefix(b" [")?;
        let a = run(r, |b| b.is_ascii_digit());
        let r = from(r, a).strip_prefix(b".").filter(|_| a > 0)?;
        let b = run(r, |c| c.is_ascii_digit());
        let r = from(r, b).strip_prefix(b"]").filter(|_| b > 0)?;
        let mut out = head.to_vec();
        out.extend_from_slice(r);
        Some(out)
    };
    cut().map_or(std::borrow::Cow::Borrowed(line), std::borrow::Cow::Owned)
}

/// The JSON the dev tool (`milkflintd dev-log-lines`) writes for one
/// input.
///
/// Every helper's answer, for `log-readers.sh` to hold against the
/// patterns in the VM.
pub fn check_line(input: &[u8]) -> serde_json::Value {
    use serde_json::{Value, json};
    let s = |b: &[u8]| Value::String(String::from_utf8_lossy(b).into_owned());
    let opt = |b: Option<&[u8]>| b.map_or(Value::Null, s);
    json!({
        "lookup": lookup(input).map_or(Value::Null, |l| json!({
            "id": s(l.id), "client": s(l.client), "what": s(l.what), "name": s(l.name),
            "word": opt(l.word), "more": opt(l.more),
        })),
        "query_type": opt(query_type(input)),
        "failed_answer": failed_answer(input),
        "wifi_daemon": wifi_daemon(input),
        "fw_trouble": fw_trouble(input).map_or(Value::Null, |(m, g)| json!([s(m), opt(g)])),
        "banip_drop": banip_drop(input),
    })
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::Value;

    /// The log-reader cases, each with what the
    /// pattern it replaced said in the VM (ucode 2026.01.16's regex).
    #[test]
    fn every_case_says_what_its_pattern_said() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("line-cases.json")).unwrap();
        assert!(cases.len() >= 470);
        let mut kinds = std::collections::HashMap::new();
        for c in &cases {
            let f = c["f"].as_str().unwrap();
            let input = c["in"].as_str().unwrap().as_bytes();
            let got = check_line(input)[f].clone();
            assert_eq!(got, c["want"], "{f} on {:?}", c["in"]);
            let some = !matches!(&got, Value::Null | Value::Bool(false));
            *kinds.entry((f.to_owned(), some)).or_insert(0) += 1;
        }
        // each answer was among them: the comparison had something to say
        for f in [
            "lookup",
            "query_type",
            "failed_answer",
            "wifi_daemon",
            "fw_trouble",
            "banip_drop",
        ] {
            for some in [true, false] {
                assert!(kinds.contains_key(&(f.to_owned(), some)), "{f} {some}");
            }
        }
    }

    #[test]
    fn stamped_and_tagged_lines() {
        let line = b"Sun Nov 29 18:52:01 2026 [1795978321.057] daemon.info dnsmasq[123]: 5 a/1 query[A] x from a";
        let s = stamped(line).unwrap();
        assert_eq!(s.ctime, b"Sun Nov 29 18:52:01 2026");
        assert_eq!(s.secs, b"1795978321");
        assert_eq!(s.frac, b"057");
        let t = tagged(s.rest).unwrap();
        assert_eq!((t.level, t.tag), (&b"info"[..], &b"dnsmasq"[..]));
        assert_eq!(t.msg, b"5 a/1 query[A] x from a");
        assert_eq!(
            tagged(b"kern.warn kernel: [ 1.0] x").unwrap().tag,
            b"kernel"
        );
        assert_eq!(tagged(b"user.notice milkflint-logs: ").unwrap().msg, b"");
        for bad in [
            &b"kern.warn kernel:x"[..],
            b"Kern.warn kernel: x",
            b"kern.warn kernel[: x",
            b"kern.warn kernel[]: x",
            b"kern.warn kernel[1: x",
            b"kern. kernel: x",
            b".warn kernel: x",
            b"kern.warn : x",
            b"kern.warn a b: x",
        ] {
            assert_eq!(tagged(bad), None, "{}", String::from_utf8_lossy(bad));
        }
        assert_eq!(stamped(b"Sun Nov 29 18:52:01 2026 [1.] x"), None);
        assert_eq!(stamped(b"Sun Nov 29 18:52:01 2026 [.5] x"), None);
        assert_eq!(stamped(b"short"), None);
        assert!(stamped(b"Sun Nov 29 18:52:01 2026 [1.5] ").is_some());
    }

    #[test]
    fn wifi_and_notable_lines() {
        let mut w = WifiLines::default();
        assert!(w.is_wifi(b"kernel", b"[ 1.0] MT7915E 0000:01:00.0: x"));
        assert!(w.is_wifi(b"kernel", b"[ 1.0] 15010000.wed: up"));
        assert!(w.is_wifi(b"kernel", b"[ 1.0] br-lan: port 3(phy1-AP0) entered"));
        assert!(!w.is_wifi(b"kernel", b"[ 1.0] eth1: Link is Up"));
        assert!(w.is_wifi(b"kernel", b"------------[ cut here ]------------"));
        assert!(w.is_wifi(b"kernel", b"anything at all"));
        assert!(w.is_wifi(b"kernel", b"---[ end trace 0 ]---"));
        assert!(!w.is_wifi(b"kernel", b"anything at all"));
        assert!(!w.is_wifi(b"hostapd", b"Unexpected Link measurement report from x"));
        assert!(w.is_wifi(b"hostapd", b"phy1-ap0: AP-ENABLED"));
        assert!(w.is_wifi(b"netifd", b"radio0 (123): x"));
        assert!(!w.is_wifi(b"netifd", b"Interface 'wan' is up"));
        assert!(notable(b"kernel", b"[ 5.1] eth1: Link is Down", b"eth1"));
        assert!(!notable(b"kernel", b"[ 5.1] eth10: Link is Down", b"eth1"));
        assert!(notable(
            b"procd",
            b"Instance dnsmasq::cfg01411c s in a crash loop 6 crashes",
            b"eth1"
        ));
        assert!(notable(b"procd", b"Instance wpad::hostapd ...", b"eth1"));
        assert!(!notable(b"procd", b"Instance uhttpd::main exited", b"eth1"));
        assert!(notable(b"netifd", b"Interface 'wan6' is now down", b"eth1"));
        assert!(!notable(
            b"netifd",
            b"Interface 'wan6x' is now down",
            b"eth1"
        ));
        let agh = b"2026/11/29 [info] starting adguard home, version v0.107";
        for (tag, msg) in [
            (&b"AdGuardHome"[..], &agh[..]),
            (b"milkflint-adguardhome", b"lookups go to dnsproxy"),
            (b"dnsmasq", b"started, version 2.91"),
            (b"dnsproxy", b"dnsproxy starting version=0.75"),
            (b"hostapd", b"phy1-ap0: AP-DISABLED"),
        ] {
            let tag_text = String::from_utf8_lossy(tag);
            assert!(notable(tag, msg, b"eth1"), "{tag_text}");
            assert!(!notable(tag, b"", b"eth1") || tag == b"milkflint-adguardhome");
            assert!(!notable(b"dropbear", msg, b"eth1"), "{tag_text}");
        }
        assert!(dns_service(b"info", b"procd", b"Instance dnsmasq::x crash"));
        assert!(dns_service(b"info", b"procd", b"crash loop of adguardhome"));
        assert!(!dns_service(b"info", b"procd", b"dnsmasq Instance x"));
        assert!(dns_service(b"warn", b"dnsmasq", b"anything"));
        assert!(dns_service(
            b"info",
            b"dnsproxy",
            b"2026/11/29 [error] x ERROR y"
        ));
        assert!(!dns_service(b"info", b"dnsproxy", b"ERROR y"));
        for (level, tag, msg) in [
            (&b"err"[..], &b"dnsmasq"[..], &b"anything"[..]),
            (b"info", b"dnsmasq", b"started, version 2.91"),
            (b"info", b"dnsmasq", b"exiting on receipt of SIGTERM"),
            (b"info", b"AdGuardHome", b"2026/11/29 [12] [error] x"),
            (b"info", b"AdGuardHome", b"2026/11/29 [12] [warn] x"),
            (b"info", b"AdGuardHome", b"2026/11/29 [12] [warning] x"),
            (b"info", b"AdGuardHome", agh),
            (b"info", b"milkflint-adguardhome", b"x"),
        ] {
            let what = String::from_utf8_lossy(msg);
            assert!(dns_service(level, tag, msg), "{what}");
            assert!(!dns_service(level, b"hostapd", msg), "{what}");
        }
        assert!(!dns_service(b"info", b"dnsmasq", b"read /etc/hosts"));
        assert!(!dns_service(b"info", b"AdGuardHome", b"[info] x"));
    }

    #[test]
    fn the_first_trouble_a_line_names() {
        let restart = &b"Hardware restart was requested"[..];
        assert_eq!(
            fw_trouble(b"phy1: Hardware restart was requested mt7915e 0:1: L1 SER"),
            Some((restart, None))
        );
        assert_eq!(
            fw_trouble(b"mt7915e 0:1: L1 SER; Hardware restart was requested"),
            Some((&b"mt7915e 0:1: L1 SER"[..], Some(&b"L1 SER"[..])))
        );
        // a line about banIP isn't one of its drops
        assert!(banip_drop(b"kern.warn kernel: [ 1.0] banIP/x: IN=eth1"));
        assert!(!banip_drop(b"kern.warn kernel: set banIP/x is full"));
    }

    /// The same cases as the demo's router has.
    #[test]
    fn banips_lines_in_every_log() {
        let cases: Value = serde_json::from_str(include_str!("banip-lines.json")).unwrap();
        for (which, is_one) in [("banip", true), ("other", false)] {
            let lines = cases[which].as_array().unwrap();
            assert!(lines.len() > 5);
            for line in lines.iter().map(|l| l.as_str().unwrap()) {
                assert_eq!(banip_line(line.as_bytes()), is_one, "{line}");
            }
        }
    }

    #[test]
    fn dnsmasq_lookups_and_radar_lines() {
        assert!(dnsmasq_lookup_line(
            b"Sun daemon.info dnsmasq[12]: 345 192.168.1.5/5353 query[A] x from y"
        ));
        assert!(dnsmasq_lookup_line(b"x dnsmasq[1]: 2 a/b/12 reply"));
        assert!(!dnsmasq_lookup_line(b"x dnsmasq[1]: 2 /12 reply"));
        assert!(!dnsmasq_lookup_line(b"x dnsmasq[1]: 2 a/12"));
        assert!(!dnsmasq_lookup_line(b"x dnsmasq[1]: started, version 2.91"));
        assert!(!dnsmasq_lookup_line(b"x dnsmasq-dhcp[1]: 2 a/12 x"));
        assert!(!dnsmasq_lookup_line(b"x dnsmasq[a]: 2 a/12 x"));
        assert_eq!(
            &*without_epoch(b"Sun Nov 29 18:52:01 2026 [1795978321.057] phy1-ap0: DFS-CAC-START"),
            b"Sun Nov 29 18:52:01 2026 phy1-ap0: DFS-CAC-START"
        );
        assert_eq!(&*without_epoch(b"no epoch here"), b"no epoch here");
    }

    proptest! {
        #[test]
        fn helpers_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
            let _ = stamped(&bytes);
            let _ = tagged(&bytes);
            let _ = check_line(&bytes);
            let _ = wifi_kernel(&bytes);
            let _ = WifiLines::default().is_wifi(b"kernel", &bytes);
            let _ = notable(b"kernel", &bytes, b"eth1");
            let _ = dns_service(b"warn", b"procd", &bytes);
            let _ = dnsmasq_lookup_line(&bytes);
            let _ = without_epoch(&bytes);
        }

        #[test]
        fn line_shaped_input_never_panics(
            words in prop::collection::vec(prop_oneof![
                Just("mt7915e".to_owned()), Just("0000:01:00.0:".to_owned()), Just("Message".to_owned()),
                Just("(seq".to_owned()), Just("1)".to_owned()), Just("timeout".to_owned()),
                Just("firmware crash".to_owned()), Just("banIP/x".to_owned()), Just("kern.warn".to_owned()),
                Just("kernel:".to_owned()), Just("[".to_owned()), Just("]".to_owned()), Just("query[A]".to_owned()),
                Just("is".to_owned()), Just("1.2.3.4/5".to_owned()), Just(String::new()), "[ -~]{0,6}",
            ], 0..14)
        ) {
            let line = words.join(" ");
            let _ = check_line(line.as_bytes());
            let _ = fw_trouble(line.as_bytes());
        }
    }
}
