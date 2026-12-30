//! A provider's `.ovpn` file made safe: nothing left that runs a program or
//! touches the router, and the result is taken as it is a second time.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_network::openvpn::import::{MAX_LINE, sanitise, words};
use std::collections::BTreeMap;
const NEVER: &[&str] = &[
    "up",
    "down",
    "plugin",
    "script-security",
    "route-up",
    "route-pre-down",
    "ipchange",
    "tls-verify",
    "client-connect",
    "client-disconnect",
    "learn-address",
    "auth-user-pass-verify",
    "management",
    "log",
    "log-append",
    "status",
    "writepid",
    "cd",
    "chroot",
    "config",
    "iproute",
    "tmp-dir",
    "engine",
    "providers",
    "pkcs11-providers",
    "setenv",
    "setenv-safe",
    "daemon",
    "user",
    "group",
    "mark",
    "dev-node",
    "lladdr",
    "ifconfig",
    "route",
    "redirect-gateway",
    "client-config-dir",
    "tls-crypt-v2-verify",
    "tls-export-cert",
    "x509-username-field",
    "echo",
    "register-dns",
    "win-sys",
    "inetd",
    "secret",
    "down-pre",
    "up-restart",
    "up-delay",
    "auth-gen-token-secret",
    "genkey",
];
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(i) = sanitise("ovpn_out", text, &BTreeMap::new()) else {
        return;
    };
    let mut block: Option<String> = None;
    for line in i.text.split_terminator('\n') {
        assert!(line.len() <= MAX_LINE, "long line");
        if let Some(close) = &block {
            if line == close {
                block = None;
            }
            continue;
        }
        if line == "<connection>" || line == "</connection>" {
            continue;
        }
        if let Some(tag) = line.strip_prefix('<').and_then(|l| l.strip_suffix('>')) {
            block = Some(format!("</{tag}>"));
            continue;
        }
        let w = words(line).expect("a line written reads back");
        if let Some(first) = w.first() {
            assert!(
                !NEVER.contains(&first.trim_start_matches("--")),
                "kept: {line}"
            );
        }
    }
    assert!(block.is_none(), "a block left open");
    let again = sanitise("ovpn_out", &i.text, &BTreeMap::new()).expect("its own output is taken");
    assert_eq!(i.remotes, again.remotes, "remotes changed");
    assert_eq!(*i.text, *again.text, "not settled after one pass");
});
