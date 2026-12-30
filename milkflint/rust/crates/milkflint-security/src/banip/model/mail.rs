//! banIP's e-mail settings: a marked block of `/etc/msmtprc` for its
//! profile (msmtp reads it as written, so each value is checked before it's
//! written there).

use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::uc::c_str;

/// The block's first line.
pub const BEGIN: &str = "# milkflint-banip begin (managed by the web interface)";
/// Its last.
pub const END: &str = "# milkflint-banip end";

/// The settings [`text`] writes in it, `account` first.
const SETTINGS: [&str; 11] = [
    "account",
    "host",
    "port",
    "tls",
    "tls_trust_file",
    "tls_starttls",
    "from",
    "auth",
    "user",
    "password",
    "syslog",
];

/// A file's lines inside the block and outside it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Block {
    /// Between the markers.
    pub inside: Vec<String>,
    /// The rest.
    pub outside: Vec<String>,
}

/// `mail_block(text)`.
///
/// With its last line taken out by hand, the block is the settings it holds:
/// what follows, another account with its own password maybe, is the user's.
pub fn block(text: &str) -> Block {
    let mut out = Block::default();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut rest = lines.as_slice();
    while let Some((l, after)) = rest.split_first() {
        rest = after;
        if *l == BEGIN {
            let end = after.iter().position(|next| *next == END);
            let len = end.unwrap_or_else(|| settings_at(after));
            let (inside, outside) = after.split_at(len.min(after.len()));
            out.inside.extend(inside.iter().map(|&s| s.to_owned()));
            rest = outside;
        } else if *l != END {
            out.outside.push((*l).to_owned());
        }
    }
    out
}

/// How many of the lines are one account's settings as [`text`] writes them.
fn settings_at(lines: &[&str]) -> usize {
    let ours = |(i, l): (usize, &&str)| {
        setting(l)
            .is_some_and(|(name, _)| SETTINGS.contains(&name) && (i == 0) == (name == "account"))
    };
    lines
        .iter()
        .enumerate()
        .take_while(|&line| ours(line))
        .count()
}

/// `^([a-z_]+)[ \t]+(.*)$`: a setting's name and value.
fn setting(l: &str) -> Option<(&str, &str)> {
    let (name, value) = c_str(l).split_once([' ', '\t'])?;
    let ok = !name.is_empty() && name.bytes().all(|c| c.is_ascii_lowercase() || c == b'_');
    ok.then(|| (name, value.trim_start_matches([' ', '\t'])))
}

/// The block's value of `name`: the last one there is.
fn value_of<'a>(blk: &'a Block, name: &str) -> Option<&'a str> {
    let mut settings = blk.inside.iter().rev().filter_map(|l| setting(l));
    settings.find(|(k, _)| *k == name).map(|(_, value)| value)
}

/// Matches `^account[ \t]+<profile>([ \t]|$)` as a literal account name.
fn has_account_line(line: &str, profile: &str) -> bool {
    setting(line)
        .and_then(|(name, value)| (name == "account").then(|| value.strip_prefix(profile))?)
        .is_some_and(|tail| tail.is_empty() || tail.starts_with([' ', '\t']))
}

/// `mail_get`'s reply (`ok` added by the caller).
pub fn get(text: &str, profile: &str, installed: bool) -> Value {
    let blk = block(text);
    let val = |k: &str| value_of(&blk, k);
    let text_of = |k: &str| val(k).map_or(Value::Null, |x| json!(x));
    let tls = if val("tls") == Some("off") {
        json!("off")
    } else if val("tls_starttls") == Some("off") {
        json!("tls")
    } else if val("tls") == Some("on") {
        json!("starttls")
    } else {
        Value::Null
    };
    let port = val("port")
        .filter(|p| !p.is_empty())
        .map_or(Value::Null, |p| {
            super::uc::num(milkflint_core::uc::to_number(p))
        });
    let elsewhere = blk.outside.iter().any(|l| has_account_line(l, profile));
    json!({
        "ok": true,
        "installed": installed,
        "profile": profile,
        "account": text_of("account"),
        "host": text_of("host"),
        "port": port,
        "tls": tls,
        "user": text_of("user"),
        "from": text_of("from"),
        "password": val("password").is_some(),
        "elsewhere": elsewhere,
    })
}

/// `mail_set`'s arguments.
#[derive(Debug, Clone, Default)]
pub struct Settings<'a> {
    /// The server.
    pub host: Option<&'a str>,
    /// Its port.
    pub port: Option<i64>,
    /// `starttls`, `tls` or `off`.
    pub tls: Option<&'a str>,
    /// The login (none: no login).
    pub user: Option<&'a str>,
    /// Its password (none or empty: the one there is kept).
    pub password: Option<&'a str>,
    /// The sender.
    pub from: Option<&'a str>,
}

fn host_ok(h: &str) -> bool {
    (1..=253).contains(&h.len())
        && h.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
}

fn from_ok(f: &str) -> bool {
    let Some((local, domain)) = f.split_once('@') else {
        return false;
    };
    (1..=64).contains(&local.len())
        && local
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'%' | b'+' | b'-'))
        && (1..=190).contains(&domain.len())
        && domain
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
}

/// A login msmtp's file can hold as it is: no white space, control
/// characters, quotes or backslashes (the plugin's
/// `/[[:space:][:cntrl:]"'\\]/`).
fn user_ok(u: &str) -> bool {
    u.len() <= 128
        && !u
            .bytes()
            .any(|c| c == b' ' || c.is_ascii_control() || matches!(c, b'"' | b'\'' | b'\\'))
}

/// The checks `mail_set` makes, in its order: the field that's wrong.
pub fn check(a: &Settings<'_>) -> Option<&'static str> {
    if !a.host.is_some_and(|h| h.len() <= 253 && host_ok(h)) {
        return Some("host");
    }
    if !a.port.is_some_and(|p| (1..=65535).contains(&p)) {
        return Some("port");
    }
    if !a
        .tls
        .is_some_and(|t| matches!(t, "starttls" | "tls" | "off"))
    {
        return Some("tls");
    }
    if a.user.is_some_and(|u| !u.is_empty() && !user_ok(u)) {
        return Some("user");
    }
    if a.password
        .is_some_and(|p| p.len() > 128 || p.contains(['\0', '\r', '\n']))
    {
        return Some("password");
    }
    if !a.from.is_some_and(|f| f.len() <= 254 && from_ok(f)) {
        return Some("from");
    }
    None
}

/// The file with the block written for `a` (already [`check`]ed), the rest
/// as it was.
pub fn text(old: &str, profile: &str, a: &Settings<'_>) -> String {
    let blk = block(old);
    let pw = a
        .password
        .filter(|p| !p.is_empty())
        .or_else(|| value_of(&blk, "password"))
        .map(|p| Zeroizing::new(p.to_owned()));
    let tls = a.tls.unwrap_or_default();
    let mut lines = vec![
        BEGIN.to_owned(),
        format!("account {profile}"),
        format!("host {}", a.host.unwrap_or_default()),
        format!("port {}", a.port.unwrap_or_default()),
        format!("tls {}", if tls == "off" { "off" } else { "on" }),
        "tls_trust_file /etc/ssl/certs/ca-certificates.crt".to_owned(),
    ];
    if tls != "off" {
        lines.push(format!(
            "tls_starttls {}",
            if tls == "starttls" { "on" } else { "off" }
        ));
    }
    lines.push(format!("from {}", a.from.unwrap_or_default()));
    match a.user.filter(|u| !u.is_empty()) {
        Some(u) => {
            lines.push("auth on".to_owned());
            lines.push(format!("user {u}"));
            if let Some(p) = pw.filter(|p| !p.is_empty()) {
                lines.push(format!("password {}", *p));
            }
        }
        None => lines.push("auth off".to_owned()),
    }
    lines.push("syslog LOG_MAIL".to_owned());
    lines.push(END.to_owned());
    let mut outside = blk.outside;
    while outside.last().is_some_and(String::is_empty) {
        let _: Option<String> = outside.pop();
    }
    if !outside.is_empty() {
        outside.push(String::new());
    }
    outside.extend(lines);
    let mut t = outside.join("\n");
    t.push('\n');
    t
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ok() -> Settings<'static> {
        Settings {
            host: Some("smtp.example.com"),
            port: Some(587),
            tls: Some("starttls"),
            user: Some("me@example.com"),
            password: Some("p@ss word"),
            from: Some("router@example.com"),
        }
    }

    #[test]
    fn checks_in_order() {
        assert_eq!(check(&ok()), None);
        assert_eq!(
            check(&Settings {
                host: Some("a b"),
                ..ok()
            }),
            Some("host")
        );
        assert_eq!(check(&Settings { host: None, ..ok() }), Some("host"));
        assert_eq!(
            check(&Settings {
                port: Some(0),
                ..ok()
            }),
            Some("port")
        );
        assert_eq!(
            check(&Settings {
                port: Some(65536),
                ..ok()
            }),
            Some("port")
        );
        assert_eq!(
            check(&Settings {
                tls: Some("ssl"),
                ..ok()
            }),
            Some("tls")
        );
        assert_eq!(
            check(&Settings {
                user: Some("a b"),
                ..ok()
            }),
            Some("user")
        );
        assert_eq!(
            check(&Settings {
                user: Some("a'b"),
                ..ok()
            }),
            Some("user")
        );
        assert_eq!(
            check(&Settings {
                user: Some("a\u{1}b"),
                ..ok()
            }),
            Some("user"),
            "no control characters"
        );
        assert_eq!(
            check(&Settings {
                user: Some("users"),
                ..ok()
            }),
            None,
            "an s is fine"
        );
        assert_eq!(
            check(&Settings {
                user: Some(""),
                ..ok()
            }),
            None
        );
        assert_eq!(
            check(&Settings {
                password: Some("a\nb"),
                ..ok()
            }),
            Some("password")
        );
        assert_eq!(
            check(&Settings {
                from: Some("x"),
                ..ok()
            }),
            Some("from")
        );
        assert_eq!(
            check(&Settings {
                from: Some("a@b@c"),
                ..ok()
            }),
            Some("from")
        );
    }

    #[test]
    fn the_block() {
        let old = "defaults\nlogfile x\n\n# milkflint-banip begin (managed by the web interface)\naccount ban_notify\npassword  old secret\n# milkflint-banip end\n";
        let t = text(
            old,
            "ban_notify",
            &Settings {
                password: None,
                ..ok()
            },
        );
        assert_eq!(
            t,
            "defaults\nlogfile x\n\n# milkflint-banip begin (managed by the web interface)\naccount ban_notify\nhost smtp.example.com\nport 587\ntls on\ntls_trust_file /etc/ssl/certs/ca-certificates.crt\ntls_starttls on\nfrom router@example.com\nauth on\nuser me@example.com\npassword old secret\nsyslog LOG_MAIL\n# milkflint-banip end\n"
        );
        let g = get(&t, "ban_notify", true);
        assert_eq!(g["tls"], "starttls");
        assert_eq!(g["port"], 587);
        assert_eq!(g["password"], true);
        assert_eq!(g["elsewhere"], false);
        let off = text(
            "",
            "p",
            &Settings {
                tls: Some("off"),
                user: None,
                ..ok()
            },
        );
        assert!(off.contains("tls off\ntls_trust_file /etc/ssl/certs/ca-certificates.crt\nfrom"));
        assert!(off.contains("auth off"));
        assert_eq!(get(&off, "p", false)["tls"], "off");
        assert_eq!(get("account p\n", "p", false)["elsewhere"], true);
        assert_eq!(
            get("account other\n", ".*", false)["elsewhere"],
            false,
            "profile is matched literally, not as a regex"
        );
        assert_eq!(get("x\n", "a(", false)["elsewhere"], false);
    }

    /// A block someone edited: the last of two values counts, and what isn't
    /// a setting is passed over.
    #[test]
    fn a_block_read_back() {
        let block =
            |lines: &str| format!("{BEGIN}\n{lines}{END}\naccount\nAccount p\naccounts p\n");
        let text_of = |lines: &str| get(&block(lines), "p", true);
        let two =
            text_of("host a.example\n!x y\nport\nhost  b.example\ntls on\ntls_starttls off\n");
        assert_eq!(
            (&two["host"], &two["tls"]),
            (&json!("b.example"), &json!("tls"))
        );
        assert_eq!(
            (&two["port"], &two["elsewhere"]),
            (&Value::Null, &json!(false))
        );
        assert_eq!(text_of("")["tls"], Value::Null);
        let kept = text(
            &block("password one\npassword two\npasswords x\n"),
            "p",
            &Settings {
                password: None,
                ..ok()
            },
        );
        assert!(kept.contains("\npassword two\n"), "{kept}");
        let none = text(
            &block("password\n"),
            "p",
            &Settings {
                password: Some(""),
                ..ok()
            },
        );
        assert!(!none.contains("password"), "{none}");
        assert!(!from_ok("x@"));
    }

    /// Its last line taken out by hand: the user's other accounts stay, and
    /// none of what they say is taken for its own.
    #[test]
    fn a_block_without_its_end_takes_no_other_account() {
        let whole = text("logfile x\n", "p", &ok());
        let block = whole.strip_suffix(&format!("{END}\n")).unwrap();
        for others in [
            "account work\nhost mail.example.net\nuser you\npassword theirs\n",
            "\n# mine\naccount work\npassword theirs\n",
            "logfile ~/.msmtp.log\naccount work\npassword theirs\n",
            "account default : work\n",
            "",
        ] {
            let old = format!("{block}{others}");
            assert_eq!(get(&old, "p", true), get(&whole, "p", true), "{others}");
            let no_password = Settings {
                password: None,
                ..ok()
            };
            let new = text(&old, "p", &no_password);
            let settings = whole.strip_prefix("logfile x\n\n").unwrap();
            let gap = if others.is_empty() { "" } else { "\n" };
            assert_eq!(new, format!("logfile x\n\n{others}{gap}{settings}"));
        }
        // nothing after its first line, or no account's settings
        assert_eq!(super::block(BEGIN), Block::default());
        let odd = super::block(&format!("{BEGIN}\nhost a.example\naccount p\n"));
        assert_eq!(odd.inside, <[&str; 0]>::default());
    }

    proptest! {
        #[test]
        fn never_panics(old in "\\PC{0,200}", profile in "[A-Za-z0-9_]{0,10}") {
            let _ = get(&old, &profile, true);
            let _ = text(&old, &profile, &ok());
        }
    }
}
