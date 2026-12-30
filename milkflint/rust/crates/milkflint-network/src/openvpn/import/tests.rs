//! The sanitiser against providers' files and hostile ones.

use proptest::prelude::*;
use std::fmt::Write as _;

use super::*;

const CA: &str =
    "-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUQ2E=\nAbC+/9==\n-----END CERTIFICATE-----";
const KEY: &str = "-----BEGIN PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg\n-----END PRIVATE KEY-----";
const ENC_KEY: &str = "-----BEGIN ENCRYPTED PRIVATE KEY-----\nMIHsMFcGCSqGSIb3DQEFDTBKMCkGCSqGSIb3DQEFDDAcBAh=\n-----END ENCRYPTED PRIVATE KEY-----";
const TA: &str = "-----BEGIN OpenVPN Static key V1-----\n0123456789abcdef0123456789abcdef\n-----END OpenVPN Static key V1-----";

fn no_files() -> BTreeMap<String, SecretString> {
    BTreeMap::new()
}

fn files(list: &[(&str, &str)]) -> BTreeMap<String, SecretString> {
    list.iter()
        .map(|(k, v)| ((*k).to_owned(), SecretString::new((*v).to_owned())))
        .collect()
}

fn ok(config: &str) -> Imported {
    sanitise("ovpn_out", config, &no_files()).unwrap()
}

fn refused(config: &str) -> Refused {
    sanitise("ovpn_out", config, &no_files()).unwrap_err()
}

fn code(config: &str) -> &'static str {
    refused(config).code
}

/// The stored file's lines that aren't MilkFlint's own.
fn kept(i: &Imported) -> Vec<String> {
    const OURS: &[&str] = &[
        "# Imported by MilkFlint: only the options it allows, files inline",
        "nobind",
        "persist-key",
        "persist-tun",
        "route-noexec",
        "dns-updown disable",
        "verb 3",
    ];
    i.text
        .lines()
        .filter(|l| !OURS.contains(l) && !l.starts_with("askpass "))
        .map(str::to_owned)
        .collect()
}

/// A provider's file as they come: comments, CRLF, `--` options, inline
/// files, options a router must not run.
const PROVIDER: &str = "\u{feff}# Example VPN\r\n\
client\r\n\
dev tun\r\n\
proto udp\r\n\
remote nl1.example.net 1194\r\n\
remote 198.51.100.7 443 tcp-client\r\n\
remote-random\r\n\
resolv-retry infinite\r\n\
nobind\r\n\
persist-key\r\n\
persist-tun\r\n\
--remote-cert-tls server\r\n\
verify-x509-name \"CN=nl1 example\" name\r\n\
cipher AES-256-GCM\r\n\
auth SHA256\r\n\
auth-user-pass\r\n\
script-security 2\r\n\
up /etc/openvpn/update-resolv-conf\r\n\
down /etc/openvpn/update-resolv-conf\r\n\
redirect-gateway def1\r\n\
block-outside-dns\r\n\
verb 4\r\n\
; a comment\r\n\
<ca>\r\n\
-----BEGIN CERTIFICATE-----\r\n\
MIIBszCCAVmgAwIBAgIUQ2E=\r\n\
-----END CERTIFICATE-----\r\n\
</ca>\r\n";

#[test]
fn a_providers_file() {
    let i = ok(PROVIDER);
    assert_eq!(
        kept(&i),
        [
            "client",
            "proto udp",
            "remote nl1.example.net 1194",
            "remote 198.51.100.7 443 tcp-client",
            "remote-random",
            "resolv-retry infinite",
            "remote-cert-tls server",
            "verify-x509-name \"CN=nl1 example\" name",
            "cipher AES-256-GCM",
            "auth SHA256",
            "<ca>",
            "-----BEGIN CERTIFICATE-----",
            "MIIBszCCAVmgAwIBAgIUQ2E=",
            "-----END CERTIFICATE-----",
            "</ca>",
        ]
    );
    assert!(i.text.starts_with(
        "# Imported by MilkFlint: only the options it allows, files inline\nnobind\nclient\n"
    ));
    assert!(
        i.text
            .ends_with("\npersist-tun\nroute-noexec\ndns-updown disable\nverb 3\n")
    );
    assert!(!i.text.contains('\r'));
    assert_eq!(
        i.dropped,
        [
            "script-security",
            "up",
            "down",
            "redirect-gateway",
            "block-outside-dns"
        ]
    );
    assert!(i.auth);
    assert_eq!((i.username.is_none(), i.password.is_none()), (true, true));
    assert!(!i.key_password && !i.compress && i.dco);
    assert_eq!(i.notes.len(), 0);
    let r: Vec<(String, u16, String)> = i
        .remotes
        .iter()
        .map(|r| (r.host.clone(), r.port, r.proto.clone()))
        .collect();
    assert_eq!(
        r,
        [
            ("nl1.example.net".to_owned(), 1194, "udp".to_owned()),
            ("198.51.100.7".to_owned(), 443, "tcp-client".to_owned()),
        ]
    );
}

#[test]
fn reads_words_as_openvpn_does() {
    let w = |l: &str| words(l);
    assert_eq!(w("remote  a\t1194 ").unwrap(), ["remote", "a", "1194"]);
    assert_eq!(
        w(r#"x "a b" 'c d' e\ f"#).unwrap(),
        ["x", "a b", "c d", "e f"]
    );
    assert_eq!(w(r#"x "a\"b\\c""#).unwrap(), ["x", r#"a"b\c"#]);
    assert_eq!(w(r"x 'a\b'").unwrap(), ["x", r"a\b"]);
    assert_eq!(w("x # y").unwrap(), ["x"]);
    assert_eq!(w("x ;y").unwrap(), ["x"]);
    assert_eq!(w("x y#z").unwrap(), ["x", "y#z"]);
    assert_eq!(w("  # all comment").unwrap(), Vec::<String>::new());
    assert_eq!(w("").unwrap(), Vec::<String>::new());
    assert_eq!(w(r#"x """#).unwrap(), ["x", ""]);
    assert_eq!(w("x \"open"), Err("quote"));
    assert_eq!(w("x 'open"), Err("quote"));
    assert_eq!(w(r"x a\b"), Err("backslash"));
    assert_eq!(w(r"x a\"), Err("backslash"));
    assert_eq!(w(&vec!["a"; 16].join(" ")).unwrap().len(), 16);
    assert_eq!(w(&vec!["a"; 17].join(" ")), Err("too-many-args"));
}

/// Options that run programs, read or write the router's files, or change
/// its routes, addresses, users or marks.
const HOSTILE: &[&str] = &[
    "up /bin/sh",
    "down \"/bin/sh -c reboot\"",
    "route-up x",
    "route-pre-down x",
    "ipchange x",
    "tls-verify x",
    "auth-user-pass-verify x via-env",
    "client-connect x",
    "client-disconnect x",
    "learn-address x",
    "tls-crypt-v2-verify /bin/sh",
    "script-security 3",
    "plugin /usr/lib/x.so",
    "config /etc/shadow",
    "cd /",
    "chroot /",
    "log /etc/passwd",
    "log-append /etc/passwd",
    "status /etc/passwd 1",
    "writepid /etc/passwd",
    "management 0.0.0.0 7505",
    "management-client-user root",
    "route 0.0.0.0 0.0.0.0",
    "route-ipv6 ::/0",
    "redirect-gateway def1",
    "redirect-private",
    "ifconfig 10.0.0.1 10.0.0.2",
    "mark 1",
    "user root",
    "group root",
    "setenv PATH /tmp",
    "setenv-safe X y",
    "engine dynamic",
    "tls-export-cert /tmp",
    "iproute /bin/sh",
    "tmp-dir /etc",
    "dev-node /dev/sda",
    "lladdr 00:11:22:33:44:55",
    "daemon",
    "capath /etc",
    "dh /etc/shadow",
    "push-peer-info",
    "ignore-unknown-option up",
    "pkcs11-providers /x.so",
    "local 0.0.0.0",
    "lport 22",
    "bind",
    "mktun",
    "auth-gen-token",
    "client-to-client",
    "server 10.0.0.0 255.255.255.0",
    "x509-track CN",
    "keying-material-exporter a 16",
    "route-nopull",
];

#[test]
fn what_runs_programs_or_touches_the_router_is_left_out() {
    for line in HOSTILE {
        let i = ok(&format!("client\nremote vpn.example 1194\n{line}\n"));
        assert_eq!(kept(&i), ["client", "remote vpn.example 1194"], "{line}");
        let name = words(line).unwrap()[0].clone();
        assert_eq!(i.dropped, [name], "{line}");
        // and `--name` the same
        let i = ok(&format!("client\nremote vpn.example\n--{line}\n"));
        assert_eq!(kept(&i), ["client", "remote vpn.example"], "--{line}");
    }
    // all at once: the list is capped, nothing gets through
    let i = ok(&format!(
        "client\nremote vpn.example\n{}\n",
        HOSTILE.join("\n")
    ));
    assert_eq!(kept(&i), ["client", "remote vpn.example"]);
    assert_eq!(i.dropped.len(), 32);
    assert!(!i.text.contains("/etc/") && !i.text.contains("/bin/sh"));
    // MilkFlint's own (nobind, verb, askpass …) are left out without a word
    let i = ok(
        "client\nremote a\nverb 11\naskpass /etc/shadow\nnobind\npersist-tun\ndns-updown /bin/sh\n",
    );
    assert_eq!(i.dropped.len(), 0);
    assert!(
        !i.text.contains("/etc/shadow")
            && !i.text.contains("/bin/sh")
            && !i.text.contains("verb 11")
    );
}

#[test]
fn no_written_line_reads_as_an_init_option() {
    // no line written starts with an option OpenWrt's init looks for, an
    // inline file's lines included
    for evil in [
        "up x",
        "  down\tx",
        "route-up x",
        "ipchange x",
        "script-security 3",
        "dev-type tap",
    ] {
        let cfg = format!(
            "remote a\nhttp-proxy p.example 3128\n<http-proxy-user-pass>\nuser\n{evil}\n</http-proxy-user-pass>\n"
        );
        assert_eq!(code(&cfg), "bad-file", "{evil}");
        let cfg = format!(
            "remote a\n<ca>\n-----BEGIN CERTIFICATE-----\n{evil}\n-----END CERTIFICATE-----\n</ca>\n"
        );
        let r = sanitise("ovpn_out", &cfg, &no_files());
        assert!(r.is_err(), "{evil}");
    }
    // a word that only starts the same is fine
    let i = ok(
        "remote a\nhttp-proxy p.example 3128\n<http-proxy-user-pass>\nupstream\ndownload\n</http-proxy-user-pass>\n",
    );
    assert!(i.text.contains("upstream\ndownload\n"));
    // as is the whole of every file written
    for line in ok(PROVIDER).text.lines() {
        assert!(!init_would_read(line), "{line}");
    }
}

#[test]
fn a_file_with_options_spelt_differently() {
    // `--` before a name, options in any case OpenVPN takes them (it doesn't
    // fold case: `UP` is no option, so it's dropped too)
    let i = ok(
        "--client\n--remote vpn.example\n--up /bin/sh\nUP /bin/sh\n\"up\" /bin/sh\n'up' /bin/sh\n",
    );
    assert_eq!(kept(&i), ["client", "remote vpn.example"]);
    assert_eq!(i.dropped, ["up", "UP"]);
}

#[test]
fn no_way_round_the_line_reader() {
    // a newline in a quoted word can't come from one line, and the words
    // written back read the same
    let i =
        ok("remote vpn.example\nverify-x509-name 'a \"b\" \\c' name\ndhcp-option DOMAIN \"x y\"\n");
    assert!(
        i.text
            .contains("verify-x509-name \"a \\\"b\\\" \\\\c\" name\n")
    );
    for line in i.text.lines() {
        if line.starts_with('<') || line.starts_with('-') || line.starts_with('#') {
            continue;
        }
        let w = words(line).unwrap();
        let again: Vec<String> = w.iter().map(|x| quote(x)).collect();
        assert_eq!(words(&again.join(" ")).unwrap(), w);
    }
    // a word beginning with # or ; would be a comment: quoted
    let i = ok("remote vpn.example\nverify-x509-name \"#x\" name\n");
    assert!(i.text.contains("verify-x509-name \"#x\" name\n"));
}

#[test]
fn bad_text_is_refused() {
    assert_eq!(code("remote a\0\n"), "not-text");
    assert_eq!(code("remote a\x1b[2J\n"), "not-text");
    assert_eq!(code("remote a\x0b\n"), "not-text");
    assert_eq!(code(&"#".repeat(MAX_CONFIG + 1)), "too-big");
    let r = refused("client\nremote a\nverify-x509-name \"open\n");
    assert_eq!((r.code, r.line), ("quote", Some(3)));
    assert_eq!(code("remote a\ncipher a\\b\n"), "backslash");
    assert_eq!(
        code(&format!("remote a\nmute {}\n", vec!["1"; 17].join(" "))),
        "too-many-args"
    );
    // a line OpenVPN would read as two
    assert_eq!(
        code(&format!(
            "remote a\nverify-x509-name {} name\n",
            "a".repeat(260)
        )),
        "long-line"
    );
    // non-ASCII text is fine where OpenVPN takes any byte
    let i = ok("remote a\nverify-x509-name \"CN=Zürich\" name\n");
    assert!(i.text.contains("CN=Zürich"));
}

#[test]
fn servers_are_checked() {
    assert_eq!(code("client\n"), "no-remote");
    assert_eq!(code(""), "no-remote");
    assert_eq!(code("remote\n"), "bad-remote");
    assert_eq!(code("remote -x\n"), "bad-remote");
    assert_eq!(code("remote .x\n"), "bad-remote");
    assert_eq!(code("remote a;b\n"), "bad-remote");
    assert_eq!(code("remote 'a b'\n"), "bad-remote");
    assert_eq!(code("remote a 0\n"), "bad-remote");
    assert_eq!(code("remote a 65536\n"), "bad-remote");
    assert_eq!(code("remote a +1\n"), "bad-remote");
    assert_eq!(code("remote a 1194 tcp-server\n"), "bad-remote");
    assert_eq!(code("remote a 1194 udp extra\n"), "bad-remote");
    assert_eq!(code(&format!("remote {}\n", "a".repeat(254))), "bad-remote");
    assert_eq!(code("remote a\nproto tcp-server\n"), "proto");
    assert_eq!(code("remote a\nproto\n"), "proto");
    assert_eq!(code("remote a\nport x\n"), "port");
    assert_eq!(code(&"remote a\n".repeat(65)), "too-many-remotes");
    let i = ok("port 443\nproto tcp\nremote a\nremote 2001:db8::1 53 udp6\nrport 8443\n");
    let r: Vec<(u16, &str)> = i
        .remotes
        .iter()
        .map(|r| (r.port, r.proto.as_str()))
        .collect();
    assert_eq!(r, [(8443, "tcp"), (53, "udp6")]);
}

#[test]
fn refused_outright() {
    assert_eq!(code("remote a\nsecret static.key\n"), "static-key");
    assert_eq!(code("remote a\n<secret>\nx\n</secret>\n"), "static-key");
    assert_eq!(code("remote a\ndev tap0\n"), "tap");
    assert_eq!(code("remote a\ndev tap\n"), "tap");
    assert_eq!(
        code("remote a\nhttp-proxy p.example 8080 /etc/shadow\n"),
        "proxy-auth"
    );
    assert_eq!(
        code("remote a\nhttp-proxy p.example 8080 stdin\n"),
        "proxy-auth"
    );
    // what the router gives itself
    let i = ok("remote a\ndev tun0\ndev-type tun\n");
    assert_eq!(kept(&i), ["client", "remote a"]);
    assert_eq!(i.dropped.len(), 0);
}

#[test]
fn inline_blocks_as_openvpn_reads_them() {
    // not closed
    assert_eq!(code("remote a\n<ca>\nMIIB\n"), "bad-block");
    // a tag with more on its line isn't a block: OpenVPN reads it as an
    // option (unknown, dropped), and the lines after it as options too
    let i = ok("remote a\n<ca> x\n-----BEGIN CERTIFICATE-----\n");
    assert_eq!(kept(&i), ["client", "remote a"]);
    // so a close tag on its own opens a block (`/ca`) that never closes
    assert_eq!(code("remote a\n<ca> x\nAAAA\n</ca>\n"), "bad-block");
    // a block closes at its own tag only, after blanks too
    let i = ok(&format!("remote a\n<ca>\n{CA}\n  </ca>\n"));
    assert!(i.text.contains("<ca>\n-----BEGIN CERTIFICATE-----\n"));
    // a mismatched close runs to the end: not closed
    assert_eq!(
        code(&format!("remote a\n<ca>\n{CA}\n</cert>\n")),
        "bad-block"
    );
    // a block inside a block is its text: not PEM, refused
    assert_eq!(
        code("remote a\n<ca>\n<connection>\nremote b\n</connection>\n</ca>\n"),
        "bad-file"
    );
    // only the PEM blocks of a file are kept; anything else in one is refused
    let i = ok(&format!(
        "remote a\n<ca>\nBag Attributes\n  friendlyName: x\n{CA}\ntrailing words\n</ca>\n"
    ));
    assert!(!i.text.contains("Bag") && !i.text.contains("trailing"));
    assert_eq!(
        code(
            "remote a\n<ca>\n-----BEGIN CERTIFICATE-----\nup /bin/sh;\n-----END CERTIFICATE-----\n</ca>\n"
        ),
        "bad-file"
    );
    assert_eq!(code("remote a\n<ca>\nno pem at all\n</ca>\n"), "bad-file");
    assert_eq!(
        code("remote a\n<ca>\n-----BEGIN CERTIFICATE-----\nAAAA\n</ca>\n"),
        "bad-file"
    );
    // unknown blocks are dropped, named
    let i = ok("remote a\n<dh>\nx\n</dh>\n<up>\n/bin/sh\n</up>\n");
    assert_eq!(i.dropped, ["dh", "up"]);
    assert!(!i.text.contains("/bin/sh"));
}

#[test]
fn files_named_come_from_what_the_page_passed() {
    let f = files(&[("ca.crt", CA), ("C:\\vpn\\client.key", KEY), ("ta.key", TA)]);
    let cfg = "remote a\nca ca.crt\nkey \"C:\\\\Program Files\\\\client.key\"\ntls-auth /etc/openvpn/ta.key 1\n";
    let i = sanitise("ovpn_out2", cfg, &f).unwrap();
    assert_eq!(
        kept(&i),
        [
            "client",
            "remote a",
            "<ca>",
            "-----BEGIN CERTIFICATE-----",
            "MIIBszCCAVmgAwIBAgIUQ2E=",
            "AbC+/9==",
            "-----END CERTIFICATE-----",
            "</ca>",
            "<key>",
            "-----BEGIN PRIVATE KEY-----",
            "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg",
            "-----END PRIVATE KEY-----",
            "</key>",
            "<tls-auth>",
            "-----BEGIN OpenVPN Static key V1-----",
            "0123456789abcdef0123456789abcdef",
            "-----END OpenVPN Static key V1-----",
            "</tls-auth>",
            "key-direction 1",
        ]
    );
    // never from the router's disk: a file not passed is refused, by name
    let r = sanitise("ovpn_out", "remote a\nca /etc/shadow\n", &no_files()).unwrap_err();
    assert_eq!(
        (r.code, r.line, r.file.as_deref()),
        ("missing-file", Some(2), Some("shadow"))
    );
    let r = sanitise(
        "ovpn_out",
        "remote a\nca ../../etc/openvpn/ovpn_in/ca.key\n",
        &files(&[("ca.key", KEY)]),
    );
    // the name's last part only, and a key isn't a certificate's PEM… but
    // is PEM: what's inlined is only what the page passed, never a path
    assert!(
        r.unwrap()
            .text
            .contains("<ca>\n-----BEGIN PRIVATE KEY-----")
    );
    // a passed file that isn't what it should be
    let r = sanitise(
        "ovpn_out",
        "remote a\nca ca.crt\n",
        &files(&[("ca.crt", "not a certificate")]),
    )
    .unwrap_err();
    assert_eq!((r.code, r.file.as_deref()), ("bad-file", Some("ca.crt")));
    let r = sanitise(
        "ovpn_out",
        "remote a\nca ca.crt\n",
        &files(&[("ca.crt", "x\0y")]),
    )
    .unwrap_err();
    assert_eq!(r.code, "bad-file");
    let big = "A".repeat(MAX_CONFIG + 1);
    let r = sanitise(
        "ovpn_out",
        "remote a\nca ca.crt\n",
        &files(&[("ca.crt", &big)]),
    )
    .unwrap_err();
    assert_eq!(r.code, "bad-file");
    // a file whose lines would close the block early or start options
    let evil = "-----BEGIN CERTIFICATE-----\nAAAA\n</ca>\nup /bin/sh\n-----END CERTIFICATE-----";
    let r = sanitise(
        "ovpn_out",
        "remote a\nca ca.crt\n",
        &files(&[("ca.crt", evil)]),
    )
    .unwrap_err();
    assert_eq!(r.code, "bad-file");
    // too many files
    let many: BTreeMap<String, SecretString> = (0..17)
        .map(|n| (format!("f{n}"), SecretString::new(CA.to_owned())))
        .collect();
    assert_eq!(
        sanitise("ovpn_out", "remote a\n", &many).unwrap_err().code,
        "too-many-files"
    );
    // a file name the page shows: printable ASCII, and short
    let r = sanitise(
        "ovpn_out",
        &format!("remote a\nca \"ü {}\"\n", "n".repeat(100)),
        &no_files(),
    )
    .unwrap_err();
    let shown = r.file.unwrap();
    assert_eq!(shown.len(), 64);
    assert!(shown.starts_with(" nnn") && shown.chars().all(|c| c.is_ascii_graphic() || c == ' '));
    // a bad direction: dropped (OpenVPN would stop on it)
    let i = sanitise(
        "ovpn_out",
        "remote a\ntls-auth ta.key 2\n",
        &files(&[("ta.key", TA)]),
    )
    .unwrap();
    assert_eq!(i.dropped, ["tls-auth"]);
}

#[test]
fn an_option_that_says_inline_has_its_block() {
    let block = |tag: &str, text: &str| format!("<{tag}>\n{text}\n</{tag}>\n");
    let blocks = block("ca", CA.trim_end()) + &block("tls-auth", TA.trim_end());
    let i = ok(&format!(
        "remote a\nca [inline]\ntls-auth [inline] 1\n{blocks}"
    ));
    let same = ok(&format!("remote a\nkey-direction 1\n{blocks}"));
    assert_eq!(kept(&i), kept(&same));
    assert_eq!(i.dropped, same.dropped);
    // one without its block has nothing to go by
    let r = sanitise("ovpn_out", "remote a\nca [inline]\n", &no_files()).unwrap_err();
    assert_eq!((r.code, r.line), ("missing-file", Some(2)));
}

#[test]
fn credentials_become_the_tunnels() {
    let i = ok("remote a\n<auth-user-pass>\nalice\ns3cr3t pass\n</auth-user-pass>\n");
    assert!(i.auth);
    assert_eq!(i.username.as_ref().map(SecretString::expose), Some("alice"));
    assert_eq!(
        i.password.as_ref().map(SecretString::expose),
        Some("s3cr3t pass")
    );
    assert!(!i.text.contains("alice") && !i.text.contains("s3cr3t"));
    assert!(!i.text.contains("auth-user-pass"));
    // from a file passed with it
    let i = sanitise(
        "ovpn_out",
        "remote a\nauth-user-pass login.txt\n",
        &files(&[("login.txt", "bob\r\npw\r\n")]),
    )
    .unwrap();
    assert_eq!(i.username.as_ref().map(SecretString::expose), Some("bob"));
    assert_eq!(i.password.as_ref().map(SecretString::expose), Some("pw"));
    // a file not passed: asked for on the page instead
    let i = ok("remote a\nauth-user-pass /etc/openvpn/login.txt\n");
    assert!(i.auth && i.username.is_none());
    // the key's password: OpenWrt's file for it
    let i = ok(&format!("remote a\n<key>\n{ENC_KEY}\n</key>\n"));
    assert!(i.key_password);
    assert!(
        i.text
            .ends_with("verb 3\naskpass /var/run/openvpn.ovpn_out.pass\n")
    );
    let i = sanitise(
        "ovpn_out3",
        &format!("remote a\n<key>\n{KEY}\n</key>\n"),
        &no_files(),
    )
    .unwrap();
    assert!(!i.key_password && !i.text.contains("askpass"));
}

#[test]
fn connection_blocks() {
    let cfg = "nobind\nproto udp\n\
        <connection>\nremote a.example 1194\nproto tcp-client\nfloat\nup /bin/sh\n<ca>\nx\n</ca>\n</connection>\n\
        <connection>\nremote b.example\nport 443\n</connection>\n";
    let i = ok(cfg);
    assert_eq!(
        kept(&i),
        [
            "client",
            "proto udp",
            "<connection>",
            "remote a.example 1194",
            "proto tcp-client",
            "float",
            "</connection>",
            "<connection>",
            "remote b.example",
            "port 443",
            "</connection>",
        ]
    );
    assert!(i.dropped.contains(&"up".to_owned()) && i.dropped.contains(&"ca".to_owned()));
    let r: Vec<(&str, u16, &str)> = i
        .remotes
        .iter()
        .map(|r| (r.host.as_str(), r.port, r.proto.as_str()))
        .collect();
    assert_eq!(
        r,
        [("a.example", 1194, "tcp-client"), ("b.example", 443, "udp")]
    );
    // exactly one server each
    assert_eq!(
        code("<connection>\nproto udp\n</connection>\n"),
        "connection"
    );
    assert_eq!(
        code("<connection>\nremote a\nremote b\n</connection>\n"),
        "connection"
    );
    // what a connection can't have is dropped, not run
    let i = ok(
        "<connection>\nremote a\nauth-user-pass /etc/shadow\nscript-security 2\n</connection>\n",
    );
    assert_eq!(i.dropped, ["auth-user-pass", "script-security"]);
    // nested: the outer one ends at the first close, so the inner one isn't
    // closed
    assert_eq!(
        code("<connection>\nremote a\n<connection>\nremote b\n</connection>\n"),
        "bad-block"
    );
}

#[test]
fn notes_and_offload() {
    let i = ok("tls-client\nremote a\ncomp-lzo\n");
    assert!(i.compress && !i.dco);
    assert_eq!(i.notes, ["no-dco-compress"]);
    let i = ok("remote a\nfragment 1300\n");
    assert_eq!(
        (i.dco, i.notes.as_slice()),
        (false, ["no-dco-fragment", "client-added"].as_slice())
    );
    let i = ok("client\nremote a\ndata-ciphers-fallback BF-CBC\n");
    assert_eq!(
        (i.dco, i.notes.as_slice()),
        (false, ["no-dco-cipher"].as_slice())
    );
    let i = ok("client\nremote a\ndata-ciphers AES-256-GCM:CHACHA20-POLY1305\n");
    assert!(i.dco && i.notes.is_empty());
    let i = ok("client\nremote a\ndata-ciphers AES-256-CBC\n");
    assert!(!i.dco);
    let i = ok("client\nremote a\ndisable-dco\n");
    assert_eq!(
        (i.dco, i.notes.as_slice()),
        (false, ["dco-disabled"].as_slice())
    );
    let i = ok(
        "client\nremote a\nns-cert-type server\nauth-retry interact\nstatic-challenge \"PIN\" 1\n",
    );
    assert_eq!(
        kept(&i),
        [
            "client",
            "remote a",
            "remote-cert-tls server",
            "auth-retry nointeract"
        ]
    );
    assert_eq!(
        i.notes,
        ["ns-cert-type", "auth-retry-interact", "static-challenge"]
    );
    let i = ok("client\nremote a\n<pkcs12>\nMIIK\nAB+/\n=\n</pkcs12>\n");
    assert!(i.text.contains("<pkcs12>\nMIIKAB+/=\n</pkcs12>\n"));
    assert_eq!(i.notes, ["pkcs12"]);
    assert_eq!(
        code("client\nremote a\n<pkcs12>\nMII*K\n</pkcs12>\n"),
        "bad-file"
    );
}

#[test]
fn proxies_and_fingerprints() {
    let i = ok(
        "remote a\nhttp-proxy p.example 3128\nhttp-proxy-option AGENT x\n<http-proxy-user-pass>\nu\np\n</http-proxy-user-pass>\n",
    );
    assert!(i.text.contains("http-proxy p.example 3128\n"));
    assert!(
        i.text
            .contains("<http-proxy-user-pass>\nu\np\n</http-proxy-user-pass>\n")
    );
    let i = ok("remote a\nhttp-proxy p.example 3128 auto basic\n");
    assert!(i.text.contains("http-proxy p.example 3128 auto basic\n"));
    let i = ok("remote a\nhttp-proxy -p.example 3128\n");
    assert_eq!(i.dropped, ["http-proxy"]);
    let i = ok(
        "remote a\npeer-fingerprint AB:CD:EF\n<peer-fingerprint>\n# x\nAB:CD\n</peer-fingerprint>\n",
    );
    assert!(
        i.text.contains(
            "peer-fingerprint AB:CD:EF\n<peer-fingerprint>\nAB:CD\n</peer-fingerprint>\n"
        )
    );
    assert_eq!(
        code("remote a\n<peer-fingerprint>\nAB:CD; up\n</peer-fingerprint>\n"),
        "bad-file"
    );
}

#[test]
fn argument_counts() {
    // the wrong count: dropped, as OpenVPN would stop on it
    let i = ok("remote a\ncipher\nkeepalive 10\nresolv-retry infinite extra\n");
    assert_eq!(i.dropped, ["cipher", "keepalive", "resolv-retry"]);
    let i = ok("remote a\nkeepalive 10 60\nmssfix\nexplicit-exit-notify 2\n");
    assert_eq!(
        kept(&i),
        [
            "client",
            "remote a",
            "keepalive 10 60",
            "mssfix",
            "explicit-exit-notify 2"
        ]
    );
    // socks-proxy's third argument is a credentials file: not taken
    let i = ok("remote a\nsocks-proxy 127.0.0.1 1080 /etc/shadow\n");
    assert_eq!(i.dropped, ["socks-proxy"]);
    // names listed are safe for the page
    let i = ok("remote a\n\"<script>\" x\n");
    assert_eq!(i.dropped, ["?"]);
    let many = (0..40).fold(String::new(), |mut s, n| {
        s.push_str("unknown");
        s.push_str(&n.to_string());
        s.push('\n');
        s
    });
    assert_eq!(ok(&format!("remote a\n{many}")).dropped.len(), 32);
}

#[test]
fn options_kept_with_as_many_words_as_openvpn_takes() {
    for (name, min, max, in_connection) in [
        ("remote-cert-ku", 1, 8, false),
        ("dns", 1, 15, false),
        ("connect-retry-max", 1, 1, true),
        ("connect-timeout", 1, 1, true),
        ("server-poll-timeout", 1, 1, true),
        ("tun-mtu-extra", 1, 1, true),
        ("link-mtu", 1, 1, true),
        ("http-proxy-option", 1, 3, true),
    ] {
        let line = |n: usize| format!("{name}{}", " 1".repeat(n));
        for n in [min, max] {
            let i = ok(&format!("client\nremote a\n{}\n", line(n)));
            assert!(kept(&i).contains(&line(n)), "{}", line(n));
            assert!(i.dropped.is_empty(), "{}", line(n));
        }
        // (one word more than `dns` takes is more than any line may have)
        for n in [min - 1, max + 1].into_iter().filter(|n| *n < 16) {
            let i = ok(&format!("client\nremote a\n{}\n", line(n)));
            assert!(!kept(&i).contains(&line(n)), "{}", line(n));
            assert_eq!(i.dropped, [name], "{}", line(n));
        }
        let i = ok(&format!(
            "client\n<connection>\nremote a\n{}\n</connection>\n",
            line(min)
        ));
        assert_eq!(kept(&i).contains(&line(min)), in_connection, "{name}");
    }
}

#[test]
fn the_longest_line_and_the_largest_file() {
    // as OpenVPN reads them: OPTION_LINE_SIZE, less its NUL and newline
    assert_eq!((MAX_LINE, MAX_CONFIG), (254, 65_536));

    let option = |len: usize| format!("verify-x509-name {}", "x".repeat(len - 17));
    let i = ok(&format!("remote a\n{}\n", option(MAX_LINE)));
    assert!(kept(&i).contains(&option(MAX_LINE)));
    let r = refused(&format!("remote a\n{}\n", option(MAX_LINE + 1)));
    assert_eq!((r.code, r.line), ("long-line", Some(2)));

    let pem = |len: usize| {
        format!(
            "remote a\n<ca>\n-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n</ca>\n",
            "A".repeat(len)
        )
    };
    assert!(kept(&ok(&pem(MAX_LINE))).contains(&"A".repeat(MAX_LINE)));
    assert_eq!(code(&pem(MAX_LINE + 1)), "bad-file");
}

#[test]
fn a_revocation_list_is_a_file_like_the_others() {
    let crl = "-----BEGIN X509 CRL-----\nMIIB\n-----END X509 CRL-----";
    let i = ok(&format!("remote a\n<crl-verify>\n{crl}\n</crl-verify>\n"));
    assert!(
        i.text
            .contains(&format!("<crl-verify>\n{crl}\n</crl-verify>\n"))
    );
    let r = sanitise(
        "ovpn_out",
        "remote a\ncrl-verify crl.pem\n",
        &files(&[("crl.pem", crl)]),
    )
    .unwrap();
    assert!(
        r.text
            .contains(&format!("<crl-verify>\n{crl}\n</crl-verify>\n"))
    );
}

#[test]
fn tabs_stay_where_they_may_be() {
    // a tab inside a quoted word is the word's
    let i = ok("remote a\nverify-x509-name \"CN=a\tb\" name\n");
    assert!(i.text.contains("CN=a\tb"));
    // around a certificate's lines it goes
    let i = ok(
        "remote a\n<ca>\n\t-----BEGIN CERTIFICATE-----\n \tMIIB\t\n-----END CERTIFICATE-----\n</ca>\n",
    );
    assert!(kept(&i).contains(&"MIIB".to_owned()));
}

#[test]
fn a_proxys_credentials_are_plain_text() {
    let cfg = |user: &str| {
        format!(
            "remote a\nhttp-proxy p.example 3128\n<http-proxy-user-pass>\n{user}\npw\n</http-proxy-user-pass>\n"
        )
    };
    assert!(kept(&ok(&cfg("a\tb"))).contains(&"a\tb".to_owned()));
    assert_eq!(code(&cfg("us\u{e9}r")), "bad-file");
    assert_eq!(code(&cfg("user\npw\nmore")), "bad-file");
    // what another file's end would look like
    assert_eq!(code(&cfg("</ca>")), "bad-file");
    assert!(kept(&ok(&cfg(&"u".repeat(MAX_LINE)))).contains(&"u".repeat(MAX_LINE)));
    assert_eq!(code(&cfg(&"u".repeat(MAX_LINE + 1))), "bad-file");
}

#[test]
fn the_largest_files_and_the_most_of_them() {
    let config = |len: usize| format!("remote a\n#{}\n", "x".repeat(len - 11));
    assert_eq!(config(MAX_CONFIG).len(), MAX_CONFIG);
    assert_eq!(ok(&config(MAX_CONFIG)).remotes.len(), 1);
    assert_eq!(code(&config(MAX_CONFIG + 1)), "too-big");

    let with_ca = |ca: &str| {
        sanitise(
            "ovpn_out",
            "remote a\nca ca.crt\n",
            &files(&[("ca.crt", ca)]),
        )
    };
    let padded = |len: usize| format!("{CA}\n{}", "#".repeat(len - CA.len() - 1));
    assert!(with_ca(&padded(MAX_CONFIG)).is_ok());
    assert_eq!(
        with_ca(&padded(MAX_CONFIG + 1)).unwrap_err().code,
        "bad-file"
    );
    assert_eq!(with_ca(&format!("{CA}\n\0")).unwrap_err().code, "bad-file");

    let named = |n: usize| -> BTreeMap<String, SecretString> {
        (0..n)
            .map(|i| (format!("{i}.crt"), SecretString::new(CA.to_owned())))
            .collect()
    };
    assert!(sanitise("ovpn_out", "remote a\n", &named(MAX_FILES)).is_ok());
    assert_eq!(
        sanitise("ovpn_out", "remote a\n", &named(MAX_FILES + 1))
            .unwrap_err()
            .code,
        "too-many-files"
    );

    // what's stored, with its files inline
    let filled = |n: usize| {
        let body: String = (1..=n)
            .map(|i| if i % 100 == 0 { '\n' } else { 'A' })
            .collect();
        format!("-----BEGIN CERTIFICATE-----\n{body}\n-----END CERTIFICATE-----")
    };
    let rest = with_ca(&filled(150)).unwrap().text.len() - 150;
    let most = with_ca(&filled(MAX_CONFIG - rest)).unwrap();
    assert_eq!(most.text.len(), MAX_CONFIG);
    assert_eq!(
        with_ca(&filled(MAX_CONFIG - rest + 1)).unwrap_err().code,
        "too-big"
    );
}

#[test]
fn options_openvpn_takes_one_way_only() {
    // a server's own nobind stays; what's MilkFlint's for the whole file doesn't
    let i = ok("<connection>\nremote a\nnobind\npersist-tun\n</connection>\n");
    assert!(
        i.text
            .contains("<connection>\nremote a\nnobind\n</connection>\n")
    );
    for how in ["none", "nointeract"] {
        let i = ok(&format!("remote a\nauth-retry {how}\n"));
        assert!(kept(&i).contains(&format!("auth-retry {how}")));
    }
    for how in ["", " none x", " interact x", " other"] {
        let i = ok(&format!("remote a\nauth-retry{how}\n"));
        assert_eq!(i.dropped, ["auth-retry"], "{how}");
        assert!(!i.text.contains("auth-retry"), "{how}");
    }
}

#[test]
fn an_option_openvpn_would_stop_on_is_left_out() {
    // named once, however often it was there
    let i = ok(
        "client\nremote a\nns-cert-type client\npeer-fingerprint\npeer-fingerprint AB CD\nns-cert-type\n",
    );
    assert_eq!(i.dropped, ["ns-cert-type", "peer-fingerprint"]);
    assert_eq!(kept(&i), ["client", "remote a"]);
    // a line end inside quotes would start a line of its own
    assert_eq!(code("remote a\ncipher \"x\ry\"\n"), "not-text");
}

#[test]
fn a_file_of_fingerprints() {
    let with = |option: &str, name: &str| {
        sanitise(
            "ovpn_out",
            &format!("remote a\npeer-fingerprint {option}\n"),
            &files(&[(name, "# the server\nAB:CD\n")]),
        )
        .unwrap()
    };
    let block = "<peer-fingerprint>\nAB:CD\n</peer-fingerprint>\n";
    assert!(with("peers.txt", "peers.txt").text.contains(block));
    assert_eq!(
        sanitise(
            "ovpn_out",
            "remote a\npeer-fingerprint peers.txt\n",
            &files(&[("peers.txt", "AB:CD; up\n")]),
        )
        .unwrap_err()
        .code,
        "bad-file"
    );
    // too long to be a fingerprint: a file's name
    let long = "ab".repeat(101);
    assert!(with(&long, &long).text.contains(block));
}

#[test]
fn what_leaves_offload_on() {
    for (option, dco) in [
        ("allow-compression no", true),
        ("allow-compression asym", false),
        ("data-ciphers-fallback AES-256-GCM", true),
        ("data-ciphers-fallback AES-256-CBC", false),
    ] {
        let i = ok(&format!("client\nremote a\n{option}\n"));
        assert_eq!((i.dco, i.notes.is_empty()), (dco, dco), "{option}");
    }
    // one thing said once, whatever says it
    let i = ok("client\nremote a\ncomp-lzo\ncompress lz4\n");
    assert_eq!(i.notes, ["no-dco-compress"]);
}

#[test]
fn the_stored_file_reads_back_the_same() {
    // what's written, read again, keeps every option it had
    let f = files(&[("ca.crt", CA), ("client.key", KEY)]);
    let i = sanitise(
        "ovpn_out",
        &format!("{PROVIDER}\nca ca.crt\nkey client.key\n"),
        &f,
    )
    .unwrap();
    let again = sanitise("ovpn_out", &i.text, &f).unwrap();
    assert_eq!(kept(&again), kept(&i));
    assert_eq!(again.dropped.len(), 0);
}

// what looks like a tag inside an inline file is its data, to the file's
// own closing tag: OpenVPN reads it so, and so does the check
#[test]
fn a_tag_inside_an_inline_file_is_its_data() {
    let text = "remote x.example\n<http-proxy-user-pass>\n<connection>\n</http-proxy-user-pass>\n";
    let i = sanitise("ovpn_out", text, &no_files()).unwrap();
    assert!(
        i.text
            .contains("<http-proxy-user-pass>\n<connection>\n</http-proxy-user-pass>\n"),
        "{}",
        i.text.as_str()
    );
    assert!(!i.text.contains("</connection>"));
    // and it stays one file, read again
    let again = sanitise("ovpn_out", &i.text, &no_files()).unwrap();
    assert_eq!(again.text, i.text);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Whatever comes in, what's stored is lines OpenVPN reads as the
    /// words that were checked: none too long, no control characters, no
    /// option outside the allow-list.
    #[test]
    fn anything_in_safe_out(body in proptest::collection::vec(
        prop_oneof![
            "[ -~]{0,40}",
            Just("up /bin/sh".to_owned()),
            Just("<http-proxy-user-pass>".to_owned()),
            Just("</http-proxy-user-pass>".to_owned()),
            Just("route-up x".to_owned()),
            Just("<ca>".to_owned()),
            Just("</ca>".to_owned()),
            Just("<connection>".to_owned()),
            Just("</connection>".to_owned()),
            Just("remote a.example 1194".to_owned()),
            Just("-----BEGIN CERTIFICATE-----".to_owned()),
            Just("-----END CERTIFICATE-----".to_owned()),
            Just("script-security 2".to_owned()),
            Just("cipher \"a b\\\" c\"".to_owned()),
        ],
        0..30,
    )) {
        let text = format!("remote x.example\n{}", body.join("\n"));
        if let Ok(i) = sanitise("ovpn_out", &text, &no_files()) {
            let mut depth = 0_i32;
            // inside an inline file: its closing tag (its lines are its
            // data until then, as OpenVPN reads them)
            let mut file: Option<String> = None;
            for line in i.text.lines() {
                prop_assert!(line.len() <= MAX_LINE);
                prop_assert!(!init_would_read(line), "{} written", line);
                prop_assert!(!line.chars().any(|c| c.is_control() && c != '\t'));
                if let Some(close) = &file {
                    if line == close { file = None; }
                    continue;
                }
                if line == "<connection>" { depth += 1; continue; }
                if line == "</connection>" { depth -= 1; continue; }
                prop_assert!(!line.starts_with("</"), "{} closes nothing", line);
                if let Some(tag) = line.strip_prefix('<').and_then(|l| l.strip_suffix('>')) {
                    file = Some(format!("</{tag}>"));
                    continue;
                }
                if line.starts_with("-----") || line.starts_with('#') {
                    continue;
                }
                let w = words(line).unwrap();
                let name = w[0].as_str();
                prop_assert!(
                    !matches!(name, "up" | "down" | "script-security" | "plugin" | "config" | "route-up"),
                    "{} kept", name
                );
                prop_assert!(rule(name) != Rule::Drop || name == "dns-updown" || name == "askpass");
            }
            prop_assert_eq!(depth, 0);
            prop_assert!(file.is_none(), "an inline file not closed");
        }
    }
}

proptest! {
    #[test]
    fn ipv6_connection_blocks_keep_order_and_scope(
        peers in proptest::collection::vec((1u16..=u16::MAX, 1u16..=u16::MAX, any::<bool>()), 1..9),
        option in prop_oneof![Just("redirect-gateway def1"), Just("route-ipv6 ::/0"), Just("dhcp-option DNS 192.0.2.1"), Just("")],
    ) {
        let mut input = format!("client\r\npush \"{option}\"\r\n");
        let mut expected = Vec::new();
        for (suffix, port, tcp) in peers {
            let host = format!("2001:db8::{suffix:x}");
            let proto = if tcp { "tcp6-client" } else { "udp6" };
            write!(input, "<connection>\r\nproto {proto}\r\nremote {host} {port}\r\n</connection>\r\n").unwrap();
            expected.push(Remote { host, port, proto: proto.to_owned() });
        }
        let result = ok(&input);
        prop_assert_eq!(&result.remotes, &expected);
        prop_assert!(!result.text.lines().any(|line| line.starts_with("push ")));
        prop_assert_eq!(ok(&result.text).remotes, expected);
    }

    #[test]
    fn malformed_second_remote_rejects_the_profile_even_after_a_valid_block(
        port in prop_oneof![Just("0".to_owned()), (65536u32..=u32::MAX).prop_map(|n| n.to_string()), "[a-z]{1,6}"],
    ) {
        let input = format!("<connection>\nremote first.example\n</connection>\n<connection>\nremote 2001:db8::2 {port} udp6\n</connection>\n");
        prop_assert_eq!(code(&input), "bad-remote");
    }
}
