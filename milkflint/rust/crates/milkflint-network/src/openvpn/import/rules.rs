//! What's kept of a config: the allow-list, and what a value or an inline
//! file must look like.

use milkflint_core::SecretString;
use milkflint_core::names::digits;

use super::MAX_LINE;

/// What happens to an option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rule {
    /// Kept as written with `min..=max` arguments; `conn`: inside a
    /// `<connection>` block too.
    Keep { min: usize, max: usize, conn: bool },
    /// A server: `remote host [port] [proto]`.
    Remote,
    /// `proto`.
    Proto,
    /// `port`, `rport`.
    Port,
    /// A file, inline or named.
    File(Kind),
    /// `auth-user-pass`.
    Credentials,
    /// What OpenWrt's init or MilkFlint's own lines give instead: left
    /// out without a word.
    Ours,
    /// `dev`, `dev-type`: OpenWrt's init gives the tunnel's own (`tun`);
    /// a `tap` file can't work.
    Dev,
    /// `ns-cert-type server`, gone from OpenVPN 2.6: `remote-cert-tls`.
    NsCertType,
    /// `auth-retry`: `interact` would wait for a console.
    AuthRetry,
    /// `http-proxy`.
    HttpProxy,
    /// `peer-fingerprint`: a fingerprint, or a file of them.
    PeerFingerprint,
    /// The file can't be used at all.
    Refuse(&'static str),
    /// Left out, and listed.
    Drop,
}

/// A file an option names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// Certificates, keys, CRLs and OpenVPN's own keys: PEM blocks.
    Pem,
    /// The private key (PEM; maybe encrypted).
    Key,
    /// A PKCS#12 bundle (base64 inline).
    Pkcs12,
    /// `tls-auth`: a static key, and maybe a direction after it.
    TlsAuth,
    /// `crl-verify` (never `dir`).
    Crl,
    /// `http-proxy-user-pass`: kept inline only.
    ProxyCredentials,
}

const fn keep(min: usize, max: usize) -> Rule {
    Rule::Keep {
        min,
        max,
        conn: false,
    }
}

const fn conn(min: usize, max: usize) -> Rule {
    Rule::Keep {
        min,
        max,
        conn: true,
    }
}

/// The allow-list: what each option becomes. Anything not named here
/// (`up`, `down`, `script-security`, `plugin`, `config`, `route`,
/// `redirect-gateway`, `user`, `log`, `status`, `management`, `mark`,
/// `setenv`, `engine`, `tls-export-cert`, `push-peer-info`, which would
/// send the provider the router's MAC address …) is dropped.
pub(super) fn rule(name: &str) -> Rule {
    match name {
        "client"
        | "tls-client"
        | "pull"
        | "remote-random"
        | "remote-random-hostname"
        | "persist-remote-ip"
        | "persist-local-ip"
        | "ping-timer-rem"
        | "tls-exit"
        | "single-session"
        | "auth-nocache"
        | "comp-noadapt"
        | "mute-replay-warnings"
        | "allow-pull-fqdn"
        | "disable-dco"
        | "disable-occ" => keep(0, 0),
        "resolv-retry"
        | "ping"
        | "ping-restart"
        | "ping-exit"
        | "hand-window"
        | "tran-window"
        | "tls-timeout"
        | "reneg-bytes"
        | "reneg-pkts"
        | "sndbuf"
        | "rcvbuf"
        | "txqueuelen"
        | "mtu-disc"
        | "tun-mtu-max"
        | "mute"
        | "topology"
        | "key-direction"
        | "remote-cert-tls"
        | "remote-cert-eku"
        | "tls-version-max"
        | "tls-cipher"
        | "tls-ciphersuites"
        | "tls-groups"
        | "tls-cert-profile"
        | "ecdh-curve"
        | "cipher"
        | "data-ciphers"
        | "ncp-ciphers"
        | "data-ciphers-fallback"
        | "auth"
        | "allow-compression" => keep(1, 1),
        "inactive" | "reneg-sec" | "verify-x509-name" | "verify-hash" | "tls-version-min"
        | "replay-window" | "dhcp-option" => keep(1, 2),
        "comp-lzo" | "compress" => keep(0, 1),
        "keepalive" | "pull-filter" => keep(2, 2),
        "remote-cert-ku" => keep(1, 8),
        "dns" => keep(1, 15),
        "float" => conn(0, 0),
        "connect-retry-max"
        | "connect-timeout"
        | "server-poll-timeout"
        | "tun-mtu-extra"
        | "link-mtu" => conn(1, 1),
        "explicit-exit-notify" => conn(0, 1),
        "connect-retry" | "tun-mtu" | "fragment" | "socks-proxy" => conn(1, 2),
        "mssfix" => conn(0, 2),
        "http-proxy-option" => conn(1, 3),
        "remote" => Rule::Remote,
        "proto" => Rule::Proto,
        "port" | "rport" => Rule::Port,
        "ca" | "cert" | "extra-certs" | "tls-crypt" | "tls-crypt-v2" => Rule::File(Kind::Pem),
        "key" => Rule::File(Kind::Key),
        "pkcs12" => Rule::File(Kind::Pkcs12),
        "tls-auth" => Rule::File(Kind::TlsAuth),
        "crl-verify" => Rule::File(Kind::Crl),
        "http-proxy-user-pass" => Rule::File(Kind::ProxyCredentials),
        "auth-user-pass" => Rule::Credentials,
        "nobind" | "persist-key" | "persist-tun" | "route-noexec" | "dns-updown" | "verb"
        | "askpass" => Rule::Ours,
        "dev" | "dev-type" => Rule::Dev,
        "ns-cert-type" => Rule::NsCertType,
        "auth-retry" => Rule::AuthRetry,
        "http-proxy" => Rule::HttpProxy,
        "peer-fingerprint" => Rule::PeerFingerprint,
        "secret" => Rule::Refuse("static-key"),
        _ => Rule::Drop,
    }
}

/// `udp`, `tcp-client` and their one-family forms: a client's.
pub(super) fn is_client_proto(p: &str) -> bool {
    matches!(
        p,
        "udp"
            | "udp4"
            | "udp6"
            | "tcp"
            | "tcp4"
            | "tcp6"
            | "tcp-client"
            | "tcp4-client"
            | "tcp6-client"
    )
}

/// A port number (1-65535).
pub(super) fn port_of(p: &str) -> Option<u16> {
    (p.len() <= 5 && digits(p))
        .then(|| p.parse::<u16>().ok())
        .flatten()
        .filter(|n| *n > 0)
}

/// A server's name or address: `[A-Za-z0-9._:-]`, not starting with `-`.
pub(super) fn is_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && !h.starts_with(['-', '.'])
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
}

/// A data cipher kernel offload carries (AEAD).
pub(super) fn is_aead(cipher: &str) -> bool {
    let c = cipher.to_ascii_uppercase();
    c.contains("GCM") || c.contains("CHACHA20-POLY1305")
}

/// Whether a line has a character that can't be in a kept file:
/// controls, and anything past ASCII.
pub(super) fn bad_chars(line: &str) -> bool {
    line.chars()
        .any(|c| c != '\t' && (c.is_control() || !c.is_ascii()))
}

/// The PEM blocks of a file (`-----BEGIN …` to `-----END …`), trimmed,
/// without what's around them (Bag Attributes, comments). `None` when
/// there are none, a block isn't closed, or a line inside has anything
/// but PEM's characters.
pub(super) fn pem_lines(body: &[String]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut inside = false;
    for l in body {
        let l = l.trim_matches(|c: char| c == ' ' || c == '\t');
        if !inside && l.starts_with("-----BEGIN ") {
            inside = true;
        }
        if !inside {
            continue;
        }
        let pem = l.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'+' | b'/' | b'=' | b':' | b',' | b'.' | b' ' | b'-')
        });
        if !pem || l.len() > MAX_LINE {
            return None;
        }
        out.push(l.to_owned());
        if l.starts_with("-----END ") {
            inside = false;
        }
    }
    (!out.is_empty() && !inside).then_some(out)
}

/// A PKCS#12 bundle's base64, written again 64 to a line.
pub(super) fn base64_lines(body: &[String]) -> Option<Vec<String>> {
    let all: String = body
        .iter()
        .flat_map(|l| l.chars())
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if all.is_empty()
        || !all
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    {
        return None;
    }
    Some(
        all.as_bytes()
            .chunks(64)
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect(),
    )
}

/// A file of fingerprints: its `AB:CD:…` lines.
pub(super) fn fingerprint_lines(body: &[String]) -> Option<Vec<String>> {
    let out: Vec<String> = body
        .iter()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    (!out.is_empty()
        && out
            .iter()
            .all(|l| l.len() <= MAX_LINE && l.bytes().all(|b| b.is_ascii_hexdigit() || b == b':')))
    .then_some(out)
}

/// A file's first two lines: a username and a password.
pub(super) fn two_lines(body: &[String]) -> (Option<SecretString>, Option<SecretString>) {
    let mut it = body.iter().map(|l| l.strip_suffix('\r').unwrap_or(l));
    let user = it
        .next()
        .filter(|u| !u.is_empty())
        .map(|u| SecretString::new(u.to_owned()));
    let pass = it.next().map(|p| SecretString::new(p.to_owned()));
    (user, pass)
}
