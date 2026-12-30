//! AdGuard Home's settings file: read, and changed in place.
//!
//! The text as it is mustn't panic the reader. Then a valid file is made
//! from the bytes, as AdGuard Home writes them (maps, lists, quoted values,
//! a pasted certificate's lines): every value must read as it was written,
//! and still after another one is changed.
#![no_main]

use std::fmt::Write as _;

use libfuzzer_sys::fuzz_target;
use milkflint_security::adguardhome::yaml::{Repl, parse, set, value};
use serde_json::{Value, json};

const TOP: [&str; 5] = ["http", "dns", "tls", "dhcp", "schema_version"];
/// Lines a text of several lines may have: ones that would mean something
/// outside it, too.
const LINES: [&str; 7] = [
    "-----BEGIN CERTIFICATE-----",
    "MIIB",
    "",
    "port: 1",
    "- x",
    "# y",
    "---",
];

/// One value at `indent`, and what reading it must give (`None`: not checked).
fn write_value(out: &mut String, indent: usize, b: u8) -> Option<Value> {
    let pad = " ".repeat(indent);
    let n = usize::from(b / 6);
    match b % 6 {
        0 => {
            writeln!(out, " v{n}").expect("a String");
            Some(json!(format!("v{n}")))
        }
        1 => {
            writeln!(out, " 'it''s: {n} # no'").expect("a String");
            Some(json!(format!("it's: {n} # no")))
        }
        2 => {
            out.push_str(" []\n");
            Some(json!([]))
        }
        3 => {
            out.push('\n');
            let items: Vec<String> = (0..=n % 4).map(|i| format!("i{i}")).collect();
            for i in &items {
                writeln!(out, "{pad}- {i}").expect("a String");
            }
            Some(json!(items))
        }
        mark => {
            out.push_str(if mark == 4 { " |\n" } else { " >-\n" });
            for i in 0..=n % 5 {
                let line = LINES[(n + i) % LINES.len()];
                writeln!(out, "{pad}  {line}").expect("a String");
            }
            None
        }
    }
}

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let tree = parse(text);
        let _ = value(tree.as_ref(), "dns.upstream_dns");
        let _ = set(text, "dns.port", &Repl::Raw("5353".to_owned()));
    }

    let Some((pick, data)) = data.split_first() else {
        return;
    };
    let mut text = String::new();
    let mut want: Vec<(String, Option<Value>)> = Vec::new();
    for (top, bytes) in TOP.iter().zip(data.chunks(4)) {
        write!(text, "{top}:").expect("a String");
        if bytes.first().is_some_and(|b| b % 3 == 0) {
            text.push('\n');
            for (i, b) in bytes.iter().enumerate() {
                write!(text, "  k{i}:").expect("a String");
                let v = write_value(&mut text, 4, *b);
                want.push((format!("{top}.k{i}"), v));
            }
        } else {
            let v = write_value(&mut text, 2, bytes.get(1).copied().unwrap_or(0));
            want.push(((*top).to_owned(), v));
        }
    }
    let tree = parse(&text);
    for (path, v) in &want {
        if let Some(v) = v {
            assert_eq!(&value(tree.as_ref(), path), v, "{path} in\n{text}");
        }
    }
    let Some((changed, _)) = want.get(usize::from(*pick) % want.len().max(1)) else {
        return;
    };
    let next = set(&text, changed, &Repl::Raw("new".to_owned())).expect("a key that's there");
    let tree = parse(&next);
    for (path, v) in &want {
        let v = if path == changed {
            Some(json!("new"))
        } else {
            v.clone()
        };
        if let Some(v) = v {
            assert_eq!(
                value(tree.as_ref(), path),
                v,
                "{path} once {changed} changed in\n{text}\nto\n{next}"
            );
        }
    }
});
