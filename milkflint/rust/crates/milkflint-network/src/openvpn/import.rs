//! A provider's `.ovpn` file made safe to run as root (`client_import`).
//!
//! OpenVPN runs a client tunnel as root, with OpenWrt's hotplug scripts
//! allowed (`--script-security 2`), so a file from the internet must not
//! bring a way to run a program, read or write a file, or change the
//! router's routes, addresses or firewall marks. The file is read as
//! OpenVPN's own parser reads it (`options.c`: `parse_line`, inline
//! blocks), and only the options a client needs to reach its server are
//! kept: an allow-list, so an option this doesn't know (a new one, a
//! misspelt one, one that runs something) is left out and listed in
//! `dropped`. The kept options are then written out again in a form
//! OpenVPN reads back to exactly the same words: quoted where needed,
//! every line short enough for its line buffer (254 bytes), each inline
//! file's lines checked so none can end its block early.
//!
//! Files: only inline ones are kept. A file the config names (`ca ca.crt`)
//! is inlined from what the page passed in `files` (by its name, never
//! from the router's disk), or the import is refused. `auth-user-pass`
//! (named or inline) becomes the tunnel's username and password in UCI,
//! which OpenWrt's init passes as `--auth-user-pass`; a static key
//! (`secret`), a `tap` device, a file with no `remote`, or one over 64 KiB
//! is refused.
//!
//! MilkFlint's own lines go around the kept ones: `nobind` first (it's a
//! connection option, so it must come before any `<connection>` block,
//! which copies the options above it; it also keeps the client off the
//! remote access server's port), then `persist-tun` (keys always persist
//! since OpenVPN 2.7, which warns of `persist-key`),
//! `route-noexec` (netifd and the tunnel's routing table route, never
//! OpenVPN), `dns-updown disable` (the router's DNS stays the router's:
//! the VPN's forwarder takes the pushed servers) and `verb 3`; and
//! `askpass /var/run/openvpn.<tunnel>.pass` when the key is encrypted,
//! because OpenWrt's init drops its own `--askpass` when a username is set
//! too (its `openvpn_get_credentials` overwrites one with the other).

use std::collections::BTreeMap;

use milkflint_core::SecretString;
use serde::Serialize;
use zeroize::Zeroizing;

/// The largest file taken, and the largest stored.
pub const MAX_CONFIG: usize = 64 * 1024;
/// The most companion files taken.
pub const MAX_FILES: usize = 16;
/// The longest line written.
///
/// OpenVPN reads lines into a 256-byte buffer (`OPTION_LINE_SIZE`), its
/// inline files' too, so a longer line would be read as two, and the
/// second could start a new option or end a block.
pub const MAX_LINE: usize = 254;
/// The options OpenWrt's openvpn init also looks for in a config file,
/// line by line. No line written starts with one, inline files' lines
/// included, so the init and OpenVPN read the same file the same way.
const INIT_READS: &[&str] = &[
    "script-security",
    "up",
    "down",
    "route-up",
    "route-pre-down",
    "ipchange",
    "dev",
    "dev-type",
];
/// OpenVPN's `MAX_PARMS`: the most words on a line.
const MAX_WORDS: usize = 16;
/// The most servers a file may name (OpenVPN's connection list).
const MAX_REMOTES: usize = 64;
/// The most names listed in `dropped`.
const MAX_DROPPED: usize = 32;

/// Why a file can't be used: a code for the page, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// `too-big`, `not-text`, `quote`, `backslash`, `too-many-args`,
    /// `bad-block` (not closed), `static-key`, `tap`, `no-remote`,
    /// `bad-remote`, `proto`, `port`, `connection`, `too-many-remotes`,
    /// `missing-file`, `bad-file`, `too-many-files`, `proxy-auth`,
    /// `long-line`.
    pub code: &'static str,
    /// The line of the config it's about (from 1).
    pub line: Option<usize>,
    /// The companion file it's about.
    pub file: Option<String>,
}

impl Refused {
    const fn new(code: &'static str) -> Self {
        Self {
            code,
            line: None,
            file: None,
        }
    }

    const fn at(code: &'static str, line: usize) -> Self {
        Self {
            code,
            line: Some(line),
            file: None,
        }
    }

    /// About a companion file: its name as the config gave it, only its
    /// printable ASCII and at most 64 of those, for the page to show.
    fn file(code: &'static str, line: usize, file: &str) -> Self {
        let shown = file
            .chars()
            .filter(|c| c.is_ascii_graphic() || *c == ' ')
            .take(64)
            .collect();
        Self {
            code,
            line: Some(line),
            file: Some(shown),
        }
    }
}

/// A server the tunnel may connect to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Remote {
    /// Its name or address.
    pub host: String,
    /// Its port (1194 unless the file says otherwise).
    pub port: u16,
    /// `udp`, `tcp-client` … as the file says (`udp` unless it does).
    pub proto: String,
}

/// A file made safe, and what the page needs to know of it.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools, reason = "the reply's flags, one each")]
pub struct Imported {
    /// The file to store.
    pub text: Zeroizing<String>,
    /// The servers it names, in order.
    pub remotes: Vec<Remote>,
    /// It needs a username and password (`auth-user-pass`).
    pub auth: bool,
    /// The username the file itself gave.
    pub username: Option<SecretString>,
    /// The password the file itself gave.
    pub password: Option<SecretString>,
    /// Its private key is encrypted: it needs the key's password.
    pub key_password: bool,
    /// The options and blocks left out, by name (each once).
    pub dropped: Vec<String>,
    /// What the page may want to say: `client-added`, `ns-cert-type`,
    /// `auth-retry-interact`, `static-challenge`, `pkcs12`,
    /// `no-dco-compress`, `no-dco-fragment`, `no-dco-cipher`,
    /// `dco-disabled`.
    pub notes: Vec<&'static str>,
    /// It asks for compression (`comp-lzo`, `compress`): kept, as the
    /// server expects it, but it turns kernel offload off.
    pub compress: bool,
    /// Kernel offload (DCO) can carry it, as far as the file says.
    pub dco: bool,
}

// ---- reading, as OpenVPN reads ---------------------------------------------

/// Whether a line starts with one of [`INIT_READS`] as OpenWrt's init
/// matches it (`^[ \t]*<option>[ \t]+`).
fn init_would_read(line: &str) -> bool {
    let l = line.trim_start_matches([' ', '\t']);
    INIT_READS.iter().any(|o| {
        l.strip_prefix(o)
            .is_some_and(|rest| rest.starts_with([' ', '\t']))
    })
}

/// `isspace` in the C locale, and the line's end.
const fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r' | '\0')
}

/// A line's words as OpenVPN's `parse_line` takes them apart.
///
/// Blanks between words, `"…"` (with `\\`, `\"` and `\ ` escapes) and `'…'`
/// (nothing escaped) quoting, a backslash outside quotes escaping the next
/// character, and `#` or `;` at the start of a word ending the line.
///
/// # Errors
/// A quote left open, a backslash OpenVPN refuses, more than 16 words.
pub fn words(line: &str) -> Result<Vec<String>, &'static str> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        Start,
        Bare,
        Double,
        Single,
    }
    let mut out = Vec::new();
    let mut word = String::new();
    let mut state = State::Start;
    let mut backslash = false;
    for c in line.chars().chain(std::iter::once('\0')) {
        if !backslash && c == '\\' && state != State::Single {
            backslash = true;
            continue;
        }
        let mut take = None;
        let mut done = false;
        match state {
            State::Start => {
                if !is_space(c) {
                    if c == ';' || c == '#' {
                        break;
                    }
                    if !backslash && c == '"' {
                        state = State::Double;
                    } else if !backslash && c == '\'' {
                        state = State::Single;
                    } else {
                        take = Some(c);
                        state = State::Bare;
                    }
                }
            }
            State::Bare => {
                if !backslash && is_space(c) {
                    done = true;
                } else {
                    take = Some(c);
                }
            }
            State::Double => {
                if !backslash && c == '"' {
                    done = true;
                } else {
                    take = Some(c);
                }
            }
            State::Single => {
                if c == '\'' {
                    done = true;
                } else {
                    take = Some(c);
                }
            }
        }
        if done {
            out.push(std::mem::take(&mut word));
            state = State::Start;
            if out.len() > MAX_WORDS {
                return Err("too-many-args");
            }
        }
        if backslash
            && let Some(t) = take
            && t != '\0'
            && !(t == '\\' || t == '"' || is_space(t))
        {
            return Err("backslash");
        }
        backslash = false;
        if let Some(t) = take.filter(|t| *t != '\0') {
            word.push(t);
        }
    }
    if matches!(state, State::Double | State::Single) {
        return Err("quote");
    }
    // a backslash before the line's end: OpenVPN's "residual parse state"
    if state == State::Bare {
        return Err("backslash");
    }
    Ok(out)
}

/// A line with OpenVPN's leading blanks taken off.
fn trim_blank(line: &str) -> &str {
    line.trim_start_matches(|c: char| is_space(c) && c != '\0')
}

/// One option or inline file of a config.
#[derive(Debug)]
enum Item {
    /// An option: its name (any `--` taken off) and arguments.
    Opt { line: usize, words: Vec<String> },
    /// An inline file: `<tag>`, its lines, `</tag>`.
    Block {
        line: usize,
        tag: String,
        body: Zeroizing<Vec<String>>,
    },
}

/// A config's options and inline files, as OpenVPN's `read_config_file`
/// and `check_inline_file` find them; `first` is the first line's number.
fn parse(text: &str, first: usize) -> Result<Vec<Item>, Refused> {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut items = Vec::new();
    let mut at = 0_usize;
    while let Some(line) = lines.get(at) {
        let n = first.saturating_add(at);
        at = at.saturating_add(1);
        let mut w = words(line).map_err(|c| Refused::at(c, n))?;
        let Some(name) = w.first_mut() else {
            continue;
        };
        if let Some(rest) = name.strip_prefix("--") {
            *name = rest.to_owned();
        }
        let tag = match w.as_slice() {
            [one] => one
                .strip_prefix('<')
                .and_then(|t| t.strip_suffix('>'))
                .map(str::to_owned),
            _ => None,
        };
        let Some(tag) = tag else {
            items.push(Item::Opt { line: n, words: w });
            continue;
        };
        let close = format!("</{tag}>");
        let mut body = Zeroizing::new(Vec::new());
        loop {
            let Some(l) = lines.get(at) else {
                return Err(Refused::at("bad-block", n));
            };
            at = at.saturating_add(1);
            if trim_blank(l).starts_with(&close) {
                break;
            }
            body.push((*l).to_owned());
        }
        items.push(Item::Block { line: n, tag, body });
    }
    Ok(items)
}

// ---- what's kept ---------------------------------------------------------------

/// What happens to an option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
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
enum Kind {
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
fn rule(name: &str) -> Rule {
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
fn is_client_proto(p: &str) -> bool {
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
fn port_of(p: &str) -> Option<u16> {
    (!p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
        .then(|| p.parse::<u16>().ok())
        .flatten()
        .filter(|n| *n > 0)
}

/// A server's name or address: `[A-Za-z0-9._:-]`, not starting with `-`.
fn is_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && !h.starts_with(['-', '.'])
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
}

/// A data cipher kernel offload carries (AEAD).
fn is_aead(cipher: &str) -> bool {
    let c = cipher.to_ascii_uppercase();
    c.contains("GCM") || c.contains("CHACHA20-POLY1305")
}

/// Whether a line has a character that can't be in a kept file:
/// controls, and anything past ASCII.
fn bad_chars(line: &str) -> bool {
    line.chars()
        .any(|c| c != '\t' && (c.is_control() || !c.is_ascii()))
}

/// The PEM blocks of a file (`-----BEGIN …` to `-----END …`), trimmed,
/// without what's around them (Bag Attributes, comments). `None` when
/// there are none, a block isn't closed, or a line inside has anything
/// but PEM's characters.
fn pem_lines(body: &[String]) -> Option<Vec<String>> {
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
fn base64_lines(body: &[String]) -> Option<Vec<String>> {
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
fn fingerprint_lines(body: &[String]) -> Option<Vec<String>> {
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
fn two_lines(body: &[String]) -> (Option<SecretString>, Option<SecretString>) {
    let mut it = body.iter().map(|l| l.strip_suffix('\r').unwrap_or(l));
    let user = it
        .next()
        .filter(|u| !u.is_empty())
        .map(|u| SecretString::new(u.to_owned()));
    let pass = it.next().map(|p| SecretString::new(p.to_owned()));
    (user, pass)
}

/// A name as `dropped` lists it: unknown characters made safe for a page.
fn listed(name: &str) -> String {
    let ok = !name.is_empty()
        && name.len() <= 40
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    if ok { name.to_owned() } else { "?".to_owned() }
}

/// A word as OpenVPN reads it back: bare when it can be, else in double
/// quotes with `\` and `"` escaped.
fn quote(word: &str) -> String {
    let bare = !word.is_empty()
        && !word.starts_with(['#', ';'])
        && !word
            .chars()
            .any(|c| is_space(c) || matches!(c, '\\' | '"' | '\''));
    if bare {
        return word.to_owned();
    }
    let mut s = String::with_capacity(word.len().saturating_add(2));
    s.push('"');
    for c in word.chars() {
        if matches!(c, '\\' | '"') {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('"');
    s
}

/// A server as the file names it, before the defaults are known.
#[derive(Debug, Clone)]
struct RawRemote {
    host: String,
    port: Option<u16>,
    proto: Option<String>,
    /// Its `<connection>` block's own `port` and `proto`.
    block: Option<(Option<u16>, Option<String>)>,
}

/// A config being made safe.
#[allow(clippy::struct_excessive_bools, reason = "the reply's flags, one each")]
struct Work<'a> {
    tunnel: &'a str,
    files: BTreeMap<&'a str, &'a SecretString>,
    out: Zeroizing<String>,
    remotes: Vec<RawRemote>,
    port: Option<u16>,
    proto: Option<String>,
    client: bool,
    auth: bool,
    username: Option<SecretString>,
    password: Option<SecretString>,
    key_password: bool,
    dropped: Vec<String>,
    notes: Vec<&'static str>,
    compress: bool,
    dco: bool,
}

/// What a line was found in: the file itself, or a `<connection>` block
/// (its own `port` and `proto`, and how many servers it named).
#[derive(Debug, Default)]
struct Block {
    port: Option<u16>,
    proto: Option<String>,
    remotes: usize,
}

impl Work<'_> {
    fn note(&mut self, code: &'static str) {
        if !self.notes.contains(&code) {
            self.notes.push(code);
        }
    }

    fn drop_name(&mut self, name: &str) {
        let n = listed(name);
        if !self.dropped.contains(&n) && self.dropped.len() < MAX_DROPPED {
            self.dropped.push(n);
        }
    }

    /// One line of output, at most [`MAX_LINE`] bytes, and none that
    /// starts with one of [`INIT_READS`].
    fn line(&mut self, text: &str, n: usize) -> Result<(), Refused> {
        if text.len() > MAX_LINE {
            return Err(Refused::at("long-line", n));
        }
        if init_would_read(text) {
            return Err(Refused::at("bad-file", n));
        }
        self.out.push_str(text);
        self.out.push('\n');
        Ok(())
    }

    /// An option written out; read back, it must be the same words.
    fn emit(&mut self, w: &[String], n: usize) -> Result<(), Refused> {
        if w.iter()
            .any(|x| x.chars().any(|c| c.is_control() && c != '\t'))
        {
            return Err(Refused::at("not-text", n));
        }
        let text = w.iter().map(|x| quote(x)).collect::<Vec<_>>().join(" ");
        if words(&text).ok().as_deref() != Some(w) {
            return Err(Refused::at("not-text", n));
        }
        self.line(&text, n)
    }

    /// An inline file written out.
    fn emit_block(&mut self, tag: &str, lines: &[String], n: usize) -> Result<(), Refused> {
        let close = format!("</{tag}>");
        self.line(&format!("<{tag}>"), n)?;
        for l in lines {
            if bad_chars(l) || trim_blank(l).starts_with("</") || trim_blank(l).starts_with(&close)
            {
                return Err(Refused::at("bad-file", n));
            }
            self.line(l, n)?;
        }
        self.line(&close, n)
    }

    /// A file's lines, checked for its kind: (lines, encrypted).
    fn file_lines(kind: Kind, body: &[String]) -> Option<(Vec<String>, bool)> {
        match kind {
            Kind::Pem | Kind::TlsAuth | Kind::Crl => pem_lines(body).map(|l| (l, false)),
            Kind::Key => pem_lines(body).map(|l| {
                let enc = l.iter().any(|x| x.contains("ENCRYPTED"));
                (l, enc)
            }),
            Kind::Pkcs12 => base64_lines(body).map(|l| (l, false)),
            Kind::ProxyCredentials => (body.len() <= 2
                && body.iter().all(|l| !bad_chars(l) && l.len() <= MAX_LINE))
            .then(|| (body.to_vec(), false)),
        }
    }

    /// A companion file by the name an option gives (its last path part).
    fn named(&self, name: &str, n: usize) -> Result<Zeroizing<Vec<String>>, Refused> {
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let Some(text) = self.files.get(base) else {
            return Err(Refused::file("missing-file", n, base));
        };
        let t = text.expose();
        if t.len() > MAX_CONFIG || t.contains('\0') {
            return Err(Refused::file("bad-file", n, base));
        }
        Ok(Zeroizing::new(
            t.split('\n')
                .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
                .collect(),
        ))
    }

    /// An inline file kept (`tag` is the option's name).
    fn keep_file(
        &mut self,
        tag: &str,
        kind: Kind,
        body: &[String],
        n: usize,
    ) -> Result<(), Refused> {
        let Some((lines, encrypted)) = Self::file_lines(kind, body) else {
            return Err(Refused::at("bad-file", n));
        };
        if encrypted {
            self.key_password = true;
        }
        if kind == Kind::Pkcs12 {
            self.note("pkcs12");
        }
        self.emit_block(tag, &lines, n)
    }

    /// A `remote` line.
    fn remote(&mut self, w: &[String], n: usize, block: Option<&mut Block>) -> Result<(), Refused> {
        let args = w.get(1..).unwrap_or_default();
        let (Some(host), true) = (args.first(), args.len() <= 3) else {
            return Err(Refused::at("bad-remote", n));
        };
        let port = match args.get(1) {
            Some(p) => Some(port_of(p).ok_or_else(|| Refused::at("bad-remote", n))?),
            None => None,
        };
        let proto = match args.get(2) {
            Some(p) if is_client_proto(p) => Some(p.clone()),
            Some(_) => return Err(Refused::at("bad-remote", n)),
            None => None,
        };
        if !is_host(host) {
            return Err(Refused::at("bad-remote", n));
        }
        if self.remotes.len() >= MAX_REMOTES {
            return Err(Refused::at("too-many-remotes", n));
        }
        let in_block = block.is_some();
        if let Some(b) = block {
            b.remotes = b.remotes.saturating_add(1);
        }
        self.remotes.push(RawRemote {
            host: host.clone(),
            port,
            proto,
            block: in_block.then_some((None, None)),
        });
        self.emit(w, n)
    }

    /// One option, of the file (`block` none) or of a `<connection>`.
    #[allow(
        clippy::too_many_lines,
        clippy::many_single_char_names,
        reason = "one arm per kind of option, each with its own short names"
    )]
    fn option(&mut self, w: &[String], n: usize, block: Option<&mut Block>) -> Result<(), Refused> {
        let Some((name, args)) = w.split_first() else {
            return Ok(());
        };
        let in_block = block.is_some();
        let r = rule(name);
        match r {
            Rule::Keep { min, max, conn } => {
                if (in_block && !conn) || args.len() < min || args.len() > max {
                    self.drop_name(name);
                    return Ok(());
                }
                self.flags(name, args);
                self.emit(w, n)
            }
            Rule::Remote => self.remote(w, n, block),
            Rule::Proto => {
                let [p] = args else {
                    return Err(Refused::at("proto", n));
                };
                if !is_client_proto(p) {
                    return Err(Refused::at("proto", n));
                }
                match block {
                    Some(b) => b.proto = Some(p.clone()),
                    None => self.proto = Some(p.clone()),
                }
                self.emit(w, n)
            }
            Rule::Port => {
                let Some(p) = args
                    .first()
                    .filter(|_| args.len() == 1)
                    .and_then(|p| port_of(p))
                else {
                    return Err(Refused::at("port", n));
                };
                match block {
                    Some(b) => b.port = Some(p),
                    None => self.port = Some(p),
                }
                self.emit(w, n)
            }
            Rule::Ours if in_block && name == "nobind" => self.emit(w, n),
            Rule::Ours => Ok(()),
            _ if in_block => {
                self.drop_name(name);
                Ok(())
            }
            Rule::File(kind) => self.file_option(name, kind, args, n),
            Rule::Credentials => {
                self.auth = true;
                if let [file] = args {
                    let body = self.named(file, n).ok();
                    if let Some(body) = body {
                        let (u, p) = two_lines(&body);
                        self.username = u;
                        self.password = p;
                    }
                }
                Ok(())
            }
            Rule::Dev => {
                if args.first().is_some_and(|d| d.starts_with("tap")) {
                    return Err(Refused::at("tap", n));
                }
                Ok(())
            }
            Rule::NsCertType => {
                if args.first().map(String::as_str) == Some("server") {
                    self.note("ns-cert-type");
                    self.emit(&["remote-cert-tls".to_owned(), "server".to_owned()], n)
                } else {
                    self.drop_name(name);
                    Ok(())
                }
            }
            Rule::AuthRetry => match args.first().map(String::as_str) {
                Some("none" | "nointeract") if args.len() == 1 => self.emit(w, n),
                Some("interact") if args.len() == 1 => {
                    self.note("auth-retry-interact");
                    self.emit(&["auth-retry".to_owned(), "nointeract".to_owned()], n)
                }
                _ => {
                    self.drop_name(name);
                    Ok(())
                }
            },
            Rule::HttpProxy => match args {
                [host, port] | [host, port, _] | [host, port, _, _]
                    if is_host(host) && port_of(port).is_some() =>
                {
                    match args.get(2).map(String::as_str) {
                        None | Some("auto" | "auto-nct") => self.emit(w, n),
                        Some(_) => Err(Refused::at("proxy-auth", n)),
                    }
                }
                _ => {
                    self.drop_name(name);
                    Ok(())
                }
            },
            Rule::PeerFingerprint => match args {
                [fp] if fp.len() <= 200
                    && fp.bytes().all(|b| b.is_ascii_hexdigit() || b == b':') =>
                {
                    self.emit(w, n)
                }
                [file] => {
                    let body = self.named(file, n)?;
                    let Some(lines) = fingerprint_lines(&body) else {
                        return Err(Refused::at("bad-file", n));
                    };
                    self.emit_block(name, &lines, n)
                }
                _ => {
                    self.drop_name(name);
                    Ok(())
                }
            },
            Rule::Refuse(code) => Err(Refused::at(code, n)),
            Rule::Drop => {
                if name == "static-challenge" {
                    self.note("static-challenge");
                }
                self.drop_name(name);
                Ok(())
            }
        }
    }

    /// What a kept option tells of the tunnel (compression, offload).
    fn flags(&mut self, name: &str, args: &[String]) {
        match name {
            "client" | "tls-client" => self.client = true,
            "comp-lzo" | "compress" => {
                self.compress = true;
                self.dco = false;
                self.note("no-dco-compress");
            }
            "allow-compression" if args.first().map(String::as_str) != Some("no") => {
                self.dco = false;
                self.note("no-dco-compress");
            }
            "fragment" => {
                self.dco = false;
                self.note("no-dco-fragment");
            }
            "data-ciphers-fallback" if !args.first().is_some_and(|c| is_aead(c)) => {
                self.dco = false;
                self.note("no-dco-cipher");
            }
            "data-ciphers" | "ncp-ciphers"
                if !args.first().is_some_and(|c| c.split(':').any(is_aead)) =>
            {
                self.dco = false;
                self.note("no-dco-cipher");
            }
            "disable-dco" => {
                self.dco = false;
                self.note("dco-disabled");
            }
            _ => {}
        }
    }

    /// An option naming a file: its content inlined from `files`.
    fn file_option(
        &mut self,
        name: &str,
        kind: Kind,
        args: &[String],
        n: usize,
    ) -> Result<(), Refused> {
        let (file, rest) = match (kind, args) {
            (_, [f]) => (f, None),
            (Kind::TlsAuth, [f, d]) if d == "0" || d == "1" => (f, Some(d)),
            _ => {
                self.drop_name(name);
                return Ok(());
            }
        };
        let body = self.named(file, n)?;
        let base = file.rsplit(['/', '\\']).next().unwrap_or(file).to_owned();
        self.keep_file(name, kind, &body, n)
            .map_err(|e| Refused::file(e.code, n, &base))?;
        if let Some(d) = rest {
            self.emit(&["key-direction".to_owned(), d.clone()], n)?;
        }
        Ok(())
    }

    /// A `<connection>` block: its options checked as a connection's,
    /// written out inside the block again.
    fn connection(&mut self, body: &[String], n: usize) -> Result<(), Refused> {
        let text = body.join("\n");
        let items = parse(&text, n.saturating_add(1))?;
        let mut b = Block::default();
        let first = self.remotes.len();
        self.line("<connection>", n)?;
        for item in &items {
            match item {
                Item::Opt { line, words } => self.option(words, *line, Some(&mut b))?,
                Item::Block { tag, .. } => self.drop_name(tag),
            }
        }
        if b.remotes != 1 {
            return Err(Refused::at("connection", n));
        }
        for r in self.remotes.iter_mut().skip(first) {
            r.block = Some((b.port, b.proto.clone()));
        }
        self.line("</connection>", n)
    }

    /// An inline file of the config.
    fn block(&mut self, tag: &str, body: &[String], n: usize) -> Result<(), Refused> {
        if tag == "connection" {
            return self.connection(body, n);
        }
        if tag == "auth-user-pass" {
            self.auth = true;
            let (u, p) = two_lines(body);
            self.username = u;
            self.password = p;
            return Ok(());
        }
        if tag == "secret" {
            return Err(Refused::at("static-key", n));
        }
        match rule(tag) {
            Rule::PeerFingerprint => {
                let Some(lines) = fingerprint_lines(body) else {
                    return Err(Refused::at("bad-file", n));
                };
                self.emit_block(tag, &lines, n)
            }
            Rule::File(kind) => self.keep_file(tag, kind, body, n),
            _ => {
                self.drop_name(tag);
                Ok(())
            }
        }
    }

    /// The servers with their defaults filled in.
    fn remotes(&self) -> Vec<Remote> {
        self.remotes
            .iter()
            .map(|r| {
                let (bp, bproto) = r.block.clone().unwrap_or_default();
                Remote {
                    host: r.host.clone(),
                    port: r.port.or(bp).or(self.port).unwrap_or(1194),
                    proto: r
                        .proto
                        .clone()
                        .or(bproto)
                        .or_else(|| self.proto.clone())
                        .unwrap_or_else(|| "udp".to_owned()),
                }
            })
            .collect()
    }
}

/// Checks the text as a whole: its size and characters (no NUL or other
/// control but tab and line ends).
fn check_text(text: &str) -> Result<(), Refused> {
    if text.len() > MAX_CONFIG {
        return Err(Refused::new("too-big"));
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return Err(Refused::new("not-text"));
    }
    Ok(())
}

/// The file for `tunnel` made safe (see the module's notes), with its
/// companion files by name.
///
/// # Errors
/// The file can't be used: [`Refused`] says why and where.
pub fn sanitise(
    tunnel: &str,
    config: &str,
    files: &BTreeMap<String, SecretString>,
) -> Result<Imported, Refused> {
    check_text(config)?;
    if files.len() > MAX_FILES {
        return Err(Refused::new("too-many-files"));
    }
    let text = config.strip_prefix('\u{feff}').unwrap_or(config);
    let items = parse(text, 1)?;
    let mut w = Work {
        tunnel,
        files: files
            .iter()
            .map(|(k, v)| (k.rsplit(['/', '\\']).next().unwrap_or(k), v))
            .collect(),
        out: Zeroizing::new(String::new()),
        remotes: Vec::new(),
        port: None,
        proto: None,
        client: false,
        auth: false,
        username: None,
        password: None,
        key_password: false,
        dropped: Vec::new(),
        notes: Vec::new(),
        compress: false,
        dco: true,
    };
    w.line(
        "# Imported by MilkFlint: only the options it allows, files inline",
        0,
    )?;
    w.line("nobind", 0)?;
    let at = w.out.len();
    for item in &items {
        match item {
            Item::Opt { line, words } => w.option(words, *line, None)?,
            Item::Block { line, tag, body } => w.block(tag, body, *line)?,
        }
    }
    if w.remotes.is_empty() {
        return Err(Refused::new("no-remote"));
    }
    if !w.client {
        w.out.insert_str(at, "client\n");
        w.note("client-added");
    }
    for l in [
        "persist-tun",
        "route-noexec",
        "dns-updown disable",
        "verb 3",
    ] {
        w.line(l, 0)?;
    }
    if w.key_password {
        let pass = super::names::credential_files(w.tunnel).1;
        w.line(&format!("askpass {pass}"), 0)?;
    }
    if w.out.len() > MAX_CONFIG {
        return Err(Refused::new("too-big"));
    }
    let remotes = w.remotes();
    Ok(Imported {
        text: std::mem::take(&mut w.out),
        remotes,
        auth: w.auth,
        username: w.username.take(),
        password: w.password.take(),
        key_password: w.key_password,
        dropped: std::mem::take(&mut w.dropped),
        notes: std::mem::take(&mut w.notes),
        compress: w.compress,
        dco: w.dco,
    })
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    reason = "tests"
)]
mod tests;
