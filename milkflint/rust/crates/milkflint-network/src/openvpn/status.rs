//! What `status` reads, as pure functions: a server's status file (the
//! devices connected) and an instance's newest problem in the system log.

use milkflint_core::names::digits;
use serde_json::{Value, json};

/// A device connected to a server, from its status file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    /// Its certificate's common name (its section).
    pub name: String,
    /// Where it connects from (`address:port`, without OpenVPN's `udp6:`).
    pub real: String,
    /// Its address in the tunnel.
    pub virtual4: String,
    /// Its IPv6 address in the tunnel.
    pub virtual6: String,
    /// Bytes from it.
    pub rx: u64,
    /// Bytes to it.
    pub tx: u64,
    /// When it connected (Unix time).
    pub since: i64,
}

impl Client {
    /// As `status` gives it.
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name, "real": self.real,
            "virtual4": (!self.virtual4.is_empty()).then_some(&self.virtual4),
            "virtual6": (!self.virtual6.is_empty()).then_some(&self.virtual6),
            "rx": self.rx, "tx": self.tx, "since": self.since,
        })
    }
}

/// `udp6:1.2.3.4:5` → `1.2.3.4:5` (OpenVPN 2.7 writes the protocol first).
fn real_address(text: &str) -> String {
    match text.split_once(':') {
        Some((proto, rest)) if proto.starts_with("udp") || proto.starts_with("tcp") => {
            rest.to_owned()
        }
        _ => text.to_owned(),
    }
}

/// A server's status file (`status-version` 2, or 3 with tabs).
///
/// The devices connected with an address in the tunnel (one refused by
/// `ccd-exclusive` stays listed for a moment without one), and when the
/// file was written (its `TIME` line).
pub fn server_status(text: &str) -> (Vec<Client>, Option<i64>) {
    const DEFAULT: [&str; 9] = [
        "Common Name",
        "Real Address",
        "Virtual Address",
        "Virtual IPv6 Address",
        "Bytes Received",
        "Bytes Sent",
        "Connected Since",
        "Connected Since (time_t)",
        "Username",
    ];
    let mut header: Vec<String> = DEFAULT.iter().map(|s| (*s).to_owned()).collect();
    let mut clients = Vec::new();
    let mut updated = None;
    for line in text.lines() {
        let sep = if line.contains('\t') { '\t' } else { ',' };
        let mut fields = line.split(sep);
        match (fields.next(), fields.clone().next()) {
            (Some("HEADER"), Some("CLIENT_LIST")) => {
                header = fields.skip(1).map(str::to_owned).collect();
            }
            (Some("TIME"), _) => {
                updated = fields.nth(1).and_then(|t| t.trim().parse::<i64>().ok());
            }
            (Some("CLIENT_LIST"), _) => {
                let values: Vec<&str> = fields.collect();
                let get = |name: &str| {
                    header
                        .iter()
                        .position(|h| h == name)
                        .and_then(|i| values.get(i))
                        .map_or("", |v| v.trim())
                };
                let c = Client {
                    name: get("Common Name").to_owned(),
                    real: real_address(get("Real Address")),
                    virtual4: get("Virtual Address").to_owned(),
                    virtual6: get("Virtual IPv6 Address").to_owned(),
                    rx: get("Bytes Received").parse().unwrap_or(0),
                    tx: get("Bytes Sent").parse().unwrap_or(0),
                    since: get("Connected Since (time_t)").parse().unwrap_or(0),
                };
                if !c.name.is_empty() && (!c.virtual4.is_empty() || !c.virtual6.is_empty()) {
                    clients.push(c);
                }
            }
            _ => {}
        }
    }
    (clients, updated)
}

/// A line of `logread -t`: `<ctime, 24> [<secs>.<ms>] <facility.level>
/// <tag>: <message>` as (seconds, tag, message).
pub fn log_line(line: &str) -> Option<(i64, &str, &str)> {
    let rest = line.get(24..)?.strip_prefix(" [")?;
    let (stamp, rest) = rest.split_once("] ")?;
    let secs = stamp.split_once('.').map_or(stamp, |(s, _)| s);
    let secs = secs.parse::<i64>().ok()?;
    let (_level, rest) = rest.split_once(' ')?;
    let (tag, msg) = rest.split_once(": ")?;
    Some((secs, tag, msg))
}

/// Whether a syslog tag is an instance's (`openvpn(<name>)[<pid>]`, as
/// OpenWrt's init names it with `--syslog`).
pub fn is_instance_tag(tag: &str, instance: &str) -> bool {
    tag.strip_prefix("openvpn(")
        .and_then(|t| t.strip_prefix(instance))
        .and_then(|t| t.strip_prefix(')'))
        .is_some_and(|t| t.is_empty() || t.starts_with('['))
}

/// Whether a server's line is about one device (`<cn>/udp6:1.2.3.4:5 …`,
/// `udp6:1.2.3.4:5 …`, `… from [AF_INET]1.2.3.4:5`): a device's trouble,
/// or a stranger's knock, not the server's.
fn per_device(msg: &str) -> bool {
    let first = msg.split(' ').next().unwrap_or_default();
    let prefixed = first.rsplit_once(':').is_some_and(|(_, port)| digits(port));
    prefixed || msg.contains(" from [AF_INET")
}

/// What kind of trouble a line tells of, if any.
pub fn classify(msg: &str) -> Option<&'static str> {
    const KINDS: &[(&str, &[&str])] = &[
        ("auth", &["auth_failed", "auth-failure"]),
        (
            "cert",
            &[
                "verify error",
                "verify ku error",
                "verify eku error",
                "verify x509name error",
                "certificate verify failed",
                "certificate has expired",
                "certificate is not yet valid",
            ],
        ),
        (
            "cipher",
            &[
                "cipher negotiation failed",
                "failed to negotiate cipher",
                "no shared cipher",
                "cipher not supported",
            ],
        ),
        (
            "resolve",
            &[
                "resolve: cannot resolve",
                "cannot resolve host",
                "getaddrinfo failed",
                "temporary failure in name resolution",
                "name or service not known",
            ],
        ),
        (
            "tls",
            &[
                "tls error",
                "tls_error",
                "tls handshake failed",
                "tls key negotiation failed",
                "unwrapping failed",
                "hmac authentication failed",
            ],
        ),
        (
            "connect",
            &[
                "connection refused",
                "connection timed out",
                "network is unreachable",
                "no route to host",
                "host is unreachable",
                "connection-reset",
                "connection reset",
            ],
        ),
        (
            "other",
            &[
                "exiting due to fatal error",
                "options error",
                "error:",
                "fatal",
                "cannot open tun/tap",
                "cannot allocate tun/tap",
                "address already in use",
                "cannot load",
                "error opening",
            ],
        ),
    ];
    let m = msg.to_ascii_lowercase();
    KINDS
        .iter()
        .find(|(_, needles)| needles.iter().any(|n| m.contains(n)))
        .map(|(code, _)| *code)
}

/// An instance's connection by its log (`logread -t` output), with its time.
///
/// The newest `Initialization Sequence Completed` (connected) or restart or
/// exit (not connected, until the next one); `None` with neither.
///
/// OpenVPN logs both at every connection and every drop. The up and down
/// hooks it runs don't tell all: with `persist-tun`, which most providers'
/// configs set, a restart (a TLS error, the server gone quiet) keeps the
/// device and runs neither.
pub fn connection(log: &str, instance: &str) -> Option<(bool, i64)> {
    let mut last = None;
    for line in log.lines() {
        let Some((secs, tag, msg)) = log_line(line) else {
            continue;
        };
        if !is_instance_tag(tag, instance) {
            continue;
        }
        if msg.contains("Initialization Sequence Completed") {
            last = Some((true, secs));
        } else if msg.contains("received, process restarting")
            || msg.contains("received, process exiting")
            // "[<server's name>] Inactivity timeout (--ping-restart), restarting"
            || msg.contains("Inactivity timeout (")
        {
            last = Some((false, secs));
        }
    }
    last
}

/// How long an instance waits before its next try, in seconds, when that's
/// the last thing it logged (`logread -t` output).
///
/// OpenVPN doubles the wait after 5 tries of each server, up to 5 minutes.
pub fn pause(log: &str, instance: &str) -> Option<i64> {
    let (_, _, msg) = log
        .lines()
        .filter_map(log_line)
        .rfind(|(_, tag, _)| is_instance_tag(tag, instance))?;
    let (wait, _) = msg.strip_prefix("Restart pause, ")?.split_once(' ')?;
    wait.parse().ok()
}

/// The longest log line a problem carries.
const MAX_PROBLEM_LINE: usize = 300;

/// An instance's problem from the log (`logread -t` output).
///
/// The newest line that tells of trouble, when it's newer than the last
/// `Initialization Sequence Completed`. A generic "Exiting due to fatal
/// error" gives way to the line before it that says why. A server's lines
/// about one device are not the server's problem.
pub fn problem(log: &str, instance: &str, server: bool) -> Option<Value> {
    let mut found: Vec<(&'static str, &str, i64)> = Vec::new();
    for line in log.lines() {
        let Some((secs, tag, msg)) = log_line(line) else {
            continue;
        };
        if !is_instance_tag(tag, instance) {
            continue;
        }
        if msg.contains("Initialization Sequence Completed") {
            found.clear();
            continue;
        }
        if server && per_device(msg) {
            continue;
        }
        if let Some(code) = classify(msg) {
            found.push((code, msg, secs));
        }
    }
    let generic = |m: &str| m.contains("Exiting due to fatal error");
    let pick = found
        .iter()
        .rev()
        .find(|(_, m, _)| !generic(m))
        .or_else(|| found.last())?;
    let (code, msg, at) = *pick;
    let mut text: String = msg.chars().take(MAX_PROBLEM_LINE).collect();
    if text.len() < msg.len() {
        text.push('…');
    }
    Some(json!({ "code": code, "line": text, "at": at }))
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

    const STATUS: &str = "TITLE,OpenVPN 2.7.7 aarch64-openwrt-linux-gnu [SSL (OpenSSL)] [LZO] [LZ4] [EPOLL] [MH/PKTINFO] [AEAD] [DCO]
TIME,2026-12-03 18:25:09,1796322309
HEADER,CLIENT_LIST,Common Name,Real Address,Virtual Address,Virtual IPv6 Address,Bytes Received,Bytes Sent,Connected Since,Connected Since (time_t),Username,Client ID,Peer ID,Data Channel Cipher
CLIENT_LIST,ovpn_in_ab12cd34,udp6:203.0.113.7:41489,10.9.0.10,,3946,3303,2026-12-03 18:25:06,1796322306,UNDEF,0,0,AES-256-GCM
CLIENT_LIST,ovpn_in_gone,udp6:127.0.0.1:58285,,,3946,3303,2026-12-03 18:25:06,1796322306,UNDEF,1,1,BF-CBC
CLIENT_LIST,ovpn_in_v6,udp6:2001:db8::5:1194,,fd00::2,1,2,2026-12-03 18:25:06,1796322300,UNDEF,2,2,AES-256-GCM
HEADER,ROUTING_TABLE,Virtual Address,Common Name,Real Address,Last Ref,Last Ref (time_t)
ROUTING_TABLE,10.9.0.10,ovpn_in_ab12cd34,udp6:203.0.113.7:41489,2026-12-03 18:25:08,1796322308
GLOBAL_STATS,dco_enabled,1
END
";

    #[test]
    fn a_servers_devices() {
        let (clients, updated) = server_status(STATUS);
        assert_eq!(updated, Some(1_796_322_309));
        assert_eq!(clients.len(), 2, "the refused one has no address");
        assert_eq!(
            clients[0].to_json(),
            json!({ "name": "ovpn_in_ab12cd34", "real": "203.0.113.7:41489", "virtual4": "10.9.0.10",
                    "virtual6": null, "rx": 3946, "tx": 3303, "since": 1_796_322_306 })
        );
        assert_eq!(clients[1].real, "2001:db8::5:1194");
        assert_eq!(clients[1].virtual6, "fd00::2");
    }

    #[test]
    fn status_version_3_and_nonsense() {
        let v3 = STATUS.replace(',', "\t");
        assert_eq!(server_status(&v3).0.len(), 2);
        assert_eq!(server_status(""), (Vec::new(), None));
        assert_eq!(server_status("CLIENT_LIST\nTIME,x,y\n\0\n").0, Vec::new());
        // no header: OpenVPN's own order
        let (c, _) = server_status("CLIENT_LIST,a,udp4:1.2.3.4:5,10.0.0.2,,1,2,x,9,UNDEF\n");
        assert_eq!((c[0].name.as_str(), c[0].rx, c[0].since), ("a", 1, 9));
    }

    fn l(secs: i64, tag: &str, msg: &str) -> String {
        format!("Wed Dec  3 18:25:06 2026 [{secs}.123] daemon.notice {tag}: {msg}\n")
    }

    #[test]
    fn log_lines_and_tags() {
        let line = l(5, "openvpn(ovpn_out)[12]", "a: b");
        assert_eq!(
            log_line(line.trim_end()),
            Some((5, "openvpn(ovpn_out)[12]", "a: b"))
        );
        assert_eq!(log_line("short"), None);
        assert!(is_instance_tag("openvpn(ovpn_out)[12]", "ovpn_out"));
        assert!(is_instance_tag("openvpn(ovpn_out)", "ovpn_out"));
        assert!(!is_instance_tag("openvpn(ovpn_out2)[12]", "ovpn_out"));
        assert!(!is_instance_tag("openvpn(ovpn_out)x", "ovpn_out"));
        assert!(!is_instance_tag("openvpn[12]", "ovpn_out"));
    }

    #[test]
    fn kinds_of_trouble() {
        for (msg, code) in [
            ("AUTH: Received control message: AUTH_FAILED", "auth"),
            (
                "SIGTERM[soft,auth-failure] received, process exiting",
                "auth",
            ),
            (
                "VERIFY ERROR: depth=0, error=certificate has expired: CN=x",
                "cert",
            ),
            (
                "OpenSSL: error:0A000086:SSL routines::certificate verify failed",
                "cert",
            ),
            (
                "VERIFY X509NAME ERROR: CN=evil, must be milkflint-ovpn_in",
                "cert",
            ),
            (
                "OPTIONS ERROR: failed to negotiate cipher with server.",
                "cipher",
            ),
            (
                "RESOLVE: Cannot resolve host address: vpn.example.com:1194 (Name does not resolve)",
                "resolve",
            ),
            (
                "TLS Error: TLS key negotiation failed to occur within 60 seconds",
                "tls",
            ),
            ("TLS Error: TLS handshake failed", "tls"),
            (
                "TCP: connect to [AF_INET]192.0.2.1:443 failed: Connection refused",
                "connect",
            ),
            (
                "read UDPv4 [EHOSTUNREACH]: No route to host (fd=5,code=113)",
                "connect",
            ),
            (
                "Cannot open TUN/TAP dev ovpn_out: File exists (errno=17)",
                "other",
            ),
            ("Exiting due to fatal error", "other"),
        ] {
            assert_eq!(classify(msg), Some(code), "{msg}");
        }
        assert_eq!(classify("Initialization Sequence Completed"), None);
        assert_eq!(
            classify("Peer Connection Initiated with [AF_INET]192.0.2.1:1194"),
            None
        );
    }

    #[test]
    fn a_problem_only_after_the_last_success() {
        let t = "openvpn(ovpn_out)[7]";
        let mut log = l(1, t, "TLS Error: TLS handshake failed");
        log += "a line that isn't logread's: AUTH_FAILED\n";
        log += &l(2, t, "Initialization Sequence Completed");
        log += &l(
            3,
            "openvpn(ovpn_out2)[8]",
            "AUTH: Received control message: AUTH_FAILED",
        );
        assert_eq!(problem(&log, "ovpn_out", false), None);
        log += &l(4, t, "AUTH: Received control message: AUTH_FAILED");
        log += &l(5, t, "SIGTERM[soft,auth-failure] received, process exiting");
        assert_eq!(
            problem(&log, "ovpn_out", false),
            Some(
                json!({ "code": "auth", "line": "SIGTERM[soft,auth-failure] received, process exiting", "at": 5 })
            )
        );
        log += &l(6, t, "Initialization Sequence Completed");
        assert_eq!(problem(&log, "ovpn_out", false), None);
        assert_eq!(problem(&log, "ovpn_out2", false).unwrap()["code"], "auth");
    }

    #[test]
    fn a_connection_by_its_newest_start_or_drop() {
        let t = "openvpn(ovpn_out)[7]";
        assert_eq!(connection("", "ovpn_out"), None);
        let mut log = l(1, t, "Initialization Sequence Completed");
        log += &l(
            2,
            "openvpn(ovpn_out2)[8]",
            "SIGUSR1[soft,tls-error] received, process restarting",
        );
        assert_eq!(connection(&log, "ovpn_out"), Some((true, 1)));
        assert_eq!(connection(&log, "ovpn_out2"), Some((false, 2)));
        log += &l(
            3,
            t,
            "[vpn.example.net] Inactivity timeout (--ping-restart), restarting",
        );
        assert_eq!(connection(&log, "ovpn_out"), Some((false, 3)));
        log += &l(4, t, "Initialization Sequence Completed");
        log += "a line that isn't logread's: received, process exiting\n";
        assert_eq!(connection(&log, "ovpn_out"), Some((true, 4)));
        log += &l(5, t, "SIGTERM[hard,] received, process exiting");
        assert_eq!(connection(&log, "ovpn_out"), Some((false, 5)));
    }

    #[test]
    fn a_wait_is_the_last_thing_said() {
        let t = "openvpn(ovpn_out)[7]";
        assert_eq!(pause("", "ovpn_out"), None);
        let mut log = l(1, t, "Restart pause, 64 second(s)");
        log += &l(2, "openvpn(ovpn_out2)[8]", "Restart pause, 128 second(s)");
        assert_eq!(pause(&log, "ovpn_out"), Some(64));
        assert_eq!(pause(&log, "ovpn_out2"), Some(128));
        assert_eq!(pause(&log, "ovpn_in"), None);
        log += &l(66, t, "UDPv4 link local: (not bound)");
        assert_eq!(pause(&log, "ovpn_out"), None);
    }

    #[test]
    fn the_reason_before_a_fatal_exit() {
        let t = "openvpn(ovpn_out)[7]";
        let log = l(
            1,
            t,
            "Cannot open TUN/TAP dev ovpn_out: File exists (errno=17)",
        ) + &l(2, t, "Exiting due to fatal error");
        assert_eq!(
            problem(&log, "ovpn_out", false).unwrap()["line"],
            "Cannot open TUN/TAP dev ovpn_out: File exists (errno=17)"
        );
        let only = l(2, t, "Exiting due to fatal error");
        assert_eq!(problem(&only, "ovpn_out", false).unwrap()["code"], "other");
        let lengthy = l(3, t, &format!("Options error: {}", "x".repeat(500)));
        let line = problem(&lengthy, "ovpn_out", false).unwrap()["line"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(line.chars().count(), MAX_PROBLEM_LINE + 1);
    }

    #[test]
    fn a_servers_device_trouble_is_not_the_servers() {
        let t = "openvpn(ovpn_in)[9]";
        let mut log = l(1, t, "Initialization Sequence Completed");
        log += &l(
            2,
            t,
            "udp6:127.0.0.1:58285 TLS Auth Error: --client-config-dir authentication failed for common name 'x'",
        );
        log += &l(
            3,
            t,
            "ovpn_in_ab/udp6:203.0.113.7:41489 TLS Error: TLS handshake failed",
        );
        log += &l(
            4,
            t,
            "TLS Error: tls-crypt-v2 unwrapping failed from [AF_INET6]::ffff:198.51.100.9:6000",
        );
        assert_eq!(problem(&log, "ovpn_in", true), None);
        log += &l(
            5,
            t,
            "write UDPv6 []: Network is unreachable (fd=6,code=101)",
        );
        assert_eq!(problem(&log, "ovpn_in", true).unwrap()["code"], "connect");
        // a client sees the same lines as its own
        assert!(problem(&log, "ovpn_in", false).is_some());
    }
}
