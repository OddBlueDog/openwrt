//! `uci batch` as a test's router has it: it changes the configs under the
//! test's root, and complains where libuci's own does (checked against the
//! router's).

use std::fmt::Write as _;

use super::batch::quote;
use super::{Package, SAVEDIR, Section, UciValue, load, selector, valid_str, valid_text};
use crate::process::Output;
use crate::root::Root;

/// A config as libuci writes it.
pub fn text(package: &Package) -> String {
    let mut t = String::new();
    for s in &package.sections {
        t.push_str("\nconfig ");
        t.push_str(&s.stype);
        if !s.anonymous {
            t.push(' ');
            t.push_str(&quote(&s.name));
        }
        t.push('\n');
        for (name, value) in &s.options {
            let (kind, values) = match value {
                UciValue::Single(v) => ("option", std::slice::from_ref(v)),
                UciValue::List(l) => ("list", l.as_slice()),
            };
            for v in values {
                writeln!(t, "\t{kind} {name} {}", quote(v)).unwrap_or(());
            }
        }
    }
    t
}

fn put(root: &Root, path: &str, text: &str) {
    let at = root.path(path);
    if let Some(dir) = at.parent() {
        std::fs::create_dir_all(dir).unwrap_or(());
    }
    std::fs::write(at, text).unwrap_or(());
}

/// Makes `script`'s changes: each line is saved to [`SAVEDIR`] as it's read,
/// a `commit` writes the config.
///
/// It knows the commands a [`super::Batch`] writes. What it can't do is an error on
/// stderr, it goes on with the next line, and it exits with 0 whatever
/// happened. With `stops_after`, it runs out of time after so many lines.
pub fn batch(root: &Root, script: &str, stops_after: Option<usize>) -> Output {
    let mut stderr = String::new();
    for (n, line) in super::logical_lines(script).iter().enumerate() {
        if stops_after == Some(n) {
            return Output {
                timed_out: true,
                code: None,
                ..Output::default()
            };
        }
        let words = super::split_commands(line).unwrap_or_default();
        let words = words.first().map_or_default(Vec::as_slice);
        let [command, rest] = words else {
            stderr.push_str("Unknown command\n");
            continue;
        };
        let (path, value) = match rest.split_once('=') {
            Some((path, value)) => (path, Some(value)),
            None => (rest.as_str(), None),
        };
        let mut names = path.splitn(3, '.');
        let package = names.next().unwrap_or_default();
        let saved = format!("{SAVEDIR}/{package}");
        let Some(loaded) = load(root, package) else {
            stderr.push_str("uci: Entry not found\n");
            continue;
        };
        if command == "commit" {
            put(root, &format!("/etc/config/{package}"), &text(&loaded));
            root.remove(&saved);
            continue;
        }
        let (name, option) = (names.next().unwrap_or_default(), names.next());
        let mark = match command.as_str() {
            "set" => "",
            "add_list" => "|",
            "delete" => "-",
            _ => {
                stderr.push_str("Unknown command\n");
                continue;
            }
        };
        let section = loaded.section(name);
        if let Some(why) = refused(mark, name, section, option, value) {
            writeln!(stderr, "uci: {why}").unwrap_or(());
            continue;
        }
        // A batch can address @type[N], but libuci always writes the
        // section's resolved name (including cfg… names) into the delta.
        let mut change = format!("{mark}{package}.{}", section.map_or(name, |s| &s.name));
        if let Some(option) = option {
            write!(change, ".{option}").unwrap_or(());
        }
        if let Some(value) = value {
            write!(change, "={}", quote(value)).unwrap_or(());
        }
        let before = root.read_or_empty(&saved);
        put(root, &saved, &format!("{before}{change}\n"));
    }
    Output {
        stderr: stderr.into_bytes(),
        ..Output::ok("")
    }
}

/// Why `uci` doesn't make a change, in its own words. An option that isn't
/// there can be set to nothing, but not deleted.
fn refused(
    mark: &str,
    name: &str,
    section: Option<&Section>,
    option: Option<&str>,
    value: Option<&str>,
) -> Option<&'static str> {
    if option.is_some_and(|o| !valid_str(o, true, false)) || value.is_some_and(|v| !valid_text(v)) {
        return Some("Parse error (unknown) at line 1, byte 0");
    }
    if !valid_str(name, true, false) && selector(name).is_none() {
        return Some("Invalid argument");
    }
    if mark == "-" {
        let there = section.is_some_and(|s| option.is_none_or(|o| s.get(o).is_some()));
        return (!there).then_some("Entry not found");
    }
    let stype = value.filter(|v| option.is_none() && !v.is_empty());
    let bad = value.is_none()
        || (option.is_some() && section.is_none())
        || stype.is_some_and(|t| !valid_str(t, false, false));
    bad.then_some("Invalid argument")
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "tests")]
mod tests {
    use super::*;
    use crate::uci::CONFDIR;

    const FILE: &str = "config t 'a'\n\toption s 'x'\n\tlist l 'p'\n\tlist l 'q'\n\tlist one 'p'\n";

    /// What `script` made of [`FILE`]'s section, and what was said.
    fn after(script: &str) -> (String, String) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        put(&root, &format!("{CONFDIR}/t"), FILE);
        let output = batch(&root, script, None);
        assert_eq!(output.code, Some(0), "{script}");
        let options = &load(&root, "t").unwrap().sections[0].options;
        let options: Vec<String> = options
            .iter()
            .map(|(name, value)| match value {
                UciValue::Single(v) => format!("{name}={v}"),
                UciValue::List(l) => format!("{name}={l:?}"),
            })
            .collect();
        (options.join(" "), output.stderr_text())
    }

    /// Each of these was put to the router's own `uci batch`, on this file.
    #[test]
    fn it_answers_as_the_real_one() {
        const SAME: &str = r#"s=x l=["p", "q"] one=["p"]"#;
        const INVALID: &str = "uci: Invalid argument\n";
        const NOT_FOUND: &str = "uci: Entry not found\n";
        const PARSE: &str = "uci: Parse error (unknown) at line 1, byte 0\n";
        const UNKNOWN: &str = "Unknown command\n";
        for (script, options, said) in [
            // set to nothing: deleted, where it's there
            ("set t.a.absent=''", SAME, ""),
            ("set t.a.s=''", r#"l=["p", "q"] one=["p"]"#, ""),
            ("set t.a.l=''", r#"s=x one=["p"]"#, ""),
            ("set t.none=''", SAME, ""),
            ("set t.none.o=''", SAME, INVALID),
            ("set t.a.l='z'", r#"s=x l=z one=["p"]"#, ""),
            ("set t.none.o='v'", SAME, INVALID),
            ("set t.@t[5].o='v'", SAME, INVALID),
            // no word of it, and nothing done
            ("set t.@t[5]=u", SAME, ""),
            ("add_list t.a='v'", SAME, ""),
            ("set t.a.s", SAME, INVALID),
            ("set t", SAME, INVALID),
            ("set t.a.bad-name='v'", SAME, PARSE),
            ("set t.a.s='\u{1}'", SAME, PARSE),
            ("set t.bad-name.o='v'", SAME, INVALID),
            ("set t.@t[x].o='v'", SAME, INVALID),
            ("set t.a='two words'", SAME, INVALID),
            ("set t.a=two words", SAME, UNKNOWN),
            ("set none.a.o='v'", SAME, NOT_FOUND),
            ("delete t.a.absent", SAME, NOT_FOUND),
            ("delete t.none", SAME, NOT_FOUND),
            ("delete t.none.o", SAME, NOT_FOUND),
            ("delete t.@t[5].s", SAME, NOT_FOUND),
            ("delete t", SAME, INVALID),
            ("delete t.a.l='0'", r#"s=x l=["q"] one=["p"]"#, ""),
            ("delete t.a.l='7'", SAME, ""),
            // a list with nothing left in it is there until the commit
            ("delete t.a.one='0'", r#"s=x l=["p", "q"] one=[]"#, ""),
            (
                "delete t.a.one='0'\ndelete t.a.one",
                r#"s=x l=["p", "q"]"#,
                "",
            ),
            (
                "delete t.a.one='0'\ncommit t\ndelete t.a.one",
                r#"s=x l=["p", "q"]"#,
                NOT_FOUND,
            ),
            (
                "add_list t.a.s='y'",
                r#"s=["x", "y"] l=["p", "q"] one=["p"]"#,
                "",
            ),
            (
                "add_list t.a.new=''\nadd_list t.a.new='b'",
                r#"s=x l=["p", "q"] one=["p"] new=["", "b"]"#,
                "",
            ),
            (
                "set t.a.new=''\nadd_list t.a.new='b'",
                r#"s=x l=["p", "q"] one=["p"] new=["b"]"#,
                "",
            ),
            ("add_list t.a.s", SAME, INVALID),
            ("add_list t.none.o='v'", SAME, INVALID),
            ("other t.a", SAME, UNKNOWN),
        ] {
            assert_eq!(
                after(script),
                (options.to_owned(), said.to_owned()),
                "{script}"
            );
        }
    }
}
