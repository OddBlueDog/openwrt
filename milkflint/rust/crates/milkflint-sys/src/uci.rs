//! UCI config as libuci reads it, and ucode's `uci` module shows it.
//!
//! Reading is native: `/etc/config/<package>` parsed as libuci parses it
//! (`uci/file.c`: quotes, backslashes, `#` comments, `;`), anonymous
//! sections named as libuci names them (`cfg` + their place, two hex digits
//! or more, + a hash of their type, four: `uci/list.c` `uci_fixup_section`),
//! then the changes saved but not committed (`/tmp/.uci/<package>`,
//! `uci/delta.c`) on top. [`Section::to_ucode`] is ucode's section object
//! (`.anonymous`, `.type`, `.name`, `.index`, then the options).
//!
//! Writing goes through `/sbin/uci batch` (libuci itself, its locking and
//! its file format), never a shell: see [`Batch`]. Checked against libuci
//! 2025.12.02 and ucode 2026.01.16 in the QEMU VM.

use std::fmt::Write as _;
use std::io;
use std::time::Duration;

use serde_json::{Map, Value};

use crate::process::{Cmd, Runner};
use crate::root::Root;

/// Where configs are.
pub const CONFDIR: &str = "/etc/config";
/// Where changes saved but not committed are.
pub const SAVEDIR: &str = "/tmp/.uci";

/// An option's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UciValue {
    /// `option name 'value'`.
    Single(String),
    /// `list name 'value'`, in order.
    List(Vec<String>),
}

impl UciValue {
    /// The value as ucode gives it: a string, or an array of strings.
    pub fn to_ucode(&self) -> Value {
        match self {
            Self::Single(s) => Value::String(s.clone()),
            Self::List(l) => Value::Array(l.iter().cloned().map(Value::String).collect()),
        }
    }

    /// The string of a single value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Single(s) => Some(s),
            Self::List(_) => None,
        }
    }

    /// ucode's `as_list(v)` on an option: a list as-is, or a single value
    /// trimmed and split at runs of spaces and tabs (`[""]` for blanks-only,
    /// empty for empty text).
    pub fn as_words(&self) -> Vec<String> {
        match self {
            Self::List(items) => items.clone(),
            Self::Single(s) if s.is_empty() => Vec::new(),
            Self::Single(s) => {
                let t = milkflint_core::uc::trim(s);
                if t.is_empty() {
                    return vec![String::new()];
                }
                t.split([' ', '\t'])
                    .filter(|w| !w.is_empty())
                    .map(str::to_owned)
                    .collect()
            }
        }
    }
}

/// Convenience wrapper for `v.map_or_else(Vec::new, UciValue::as_words)`.
pub fn as_list(v: Option<&UciValue>) -> Vec<String> {
    v.map_or_else(Vec::new, UciValue::as_words)
}

/// An option's values as they are written: a list's items, or its one
/// value (none for an empty one), never split into words.
pub fn values(v: Option<&UciValue>) -> Vec<String> {
    match v {
        Some(UciValue::List(l)) => l.clone(),
        Some(UciValue::Single(s)) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// A section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Its name (`cfgXXXXXX` for an anonymous one).
    pub name: String,
    /// Its type.
    pub stype: String,
    /// Written without a name.
    pub anonymous: bool,
    /// Its options, in order.
    pub options: Vec<(String, UciValue)>,
}

impl Section {
    /// An option.
    pub fn get(&self, option: &str) -> Option<&UciValue> {
        self.options
            .iter()
            .find(|(n, _)| n == option)
            .map(|(_, v)| v)
    }

    /// A single option's text.
    pub fn get_str(&self, option: &str) -> Option<&str> {
        self.get(option).and_then(UciValue::as_str)
    }

    /// ucode's section object; `index` as `foreach` and `get_all(package)`
    /// give it (the section's place among all of the package's).
    pub fn to_ucode(&self, index: Option<usize>) -> Value {
        let mut m = Map::new();
        drop(m.insert(".anonymous".into(), Value::Bool(self.anonymous)));
        drop(m.insert(".type".into(), Value::String(self.stype.clone())));
        drop(m.insert(".name".into(), Value::String(self.name.clone())));
        if let Some(i) = index {
            drop(m.insert(".index".into(), Value::from(i)));
        }
        for (k, v) in &self.options {
            drop(m.insert(k.clone(), v.to_ucode()));
        }
        Value::Object(m)
    }

    /// A file's `option name ''` does nothing in libuci: the parser's
    /// pointer is never a complete lookup, so `uci_set` returns early (the
    /// option stays as it was, or isn't made).
    fn set_unless_empty(&mut self, option: &str, value: &str) {
        if !value.is_empty() {
            self.set(option, UciValue::Single(value.to_owned()));
        }
    }

    /// A delta's `pkg.section.option=''`: libuci deletes the option.
    fn set_or_delete(&mut self, option: &str, value: &str) {
        if value.is_empty() {
            self.options.retain(|(n, _)| n != option);
        } else {
            self.set(option, UciValue::Single(value.to_owned()));
        }
    }

    fn set(&mut self, option: &str, value: UciValue) {
        match self.options.iter_mut().find(|(n, _)| n == option) {
            Some((_, v)) => *v = value,
            None => self.options.push((option.to_owned(), value)),
        }
    }

    fn add_list(&mut self, option: &str, value: &str) {
        match self.options.iter_mut().find(|(n, _)| n == option) {
            Some((_, UciValue::List(l))) => l.push(value.to_owned()),
            // libuci: a list added to a single value makes both a list
            Some((_, v @ UciValue::Single(_))) => {
                let old = v.as_str().unwrap_or_default().to_owned();
                *v = UciValue::List(vec![old, value.to_owned()]);
            }
            None => self
                .options
                .push((option.to_owned(), UciValue::List(vec![value.to_owned()]))),
        }
    }
}

/// A config.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Package {
    /// Its name.
    pub name: String,
    /// Its sections, in order.
    pub sections: Vec<Section>,
}

/// djb's hash, as libuci's `djbhash`.
fn djbhash(seed: Option<u32>, s: &str) -> u32 {
    let mut h = seed.unwrap_or(5381);
    for b in s.bytes() {
        // C's `char` is signed on most targets but unsigned on ARM; libuci's
        // names come from type names, which are [A-Za-z0-9_-]: no difference
        h = h.wrapping_shl(5).wrapping_add(h).wrapping_add(u32::from(b));
    }
    h & 0x7FFF_FFFF
}

impl Package {
    /// A section by name, or by libuci's extended syntax (`@type[N]`,
    /// `@type[-1]` for the last, `@[N]` for any type).
    pub fn section(&self, name: &str) -> Option<&Section> {
        if let Some(ext) = name.strip_prefix('@') {
            let (stype, rest) = ext.split_once('[').unwrap_or((ext, "0]"));
            let n: i64 = rest.strip_suffix(']')?.parse().ok()?;
            let matching: Vec<&Section> = self
                .sections
                .iter()
                .filter(|s| stype.is_empty() || s.stype == stype)
                .collect();
            let len = i64::try_from(matching.len()).ok()?;
            let at = if n < 0 { len.checked_add(n)? } else { n };
            return matching.get(usize::try_from(at).ok()?).copied();
        }
        self.sections.iter().find(|s| s.name == name)
    }

    fn section_mut(&mut self, name: &str) -> Option<&mut Section> {
        self.sections.iter_mut().find(|s| s.name == name)
    }

    /// An option of a section.
    pub fn get(&self, section: &str, option: &str) -> Option<&UciValue> {
        self.section(section)?.get(option)
    }

    /// A single option's text.
    pub fn get_str(&self, section: &str, option: &str) -> Option<&str> {
        self.get(section, option).and_then(UciValue::as_str)
    }

    /// The sections of a type (`foreach`), with their place among all.
    pub fn of_type<'a>(
        &'a self,
        stype: &'a str,
    ) -> impl Iterator<Item = (usize, &'a Section)> + 'a {
        self.sections
            .iter()
            .enumerate()
            .filter(move |(_, s)| s.stype == stype)
    }

    /// ucode's `get_all(package)`: `{ name: section }`, each with `.index`.
    pub fn to_ucode(&self) -> Value {
        Value::Object(
            self.sections
                .iter()
                .enumerate()
                .map(|(i, s)| (s.name.clone(), s.to_ucode(Some(i))))
                .collect(),
        )
    }

    /// Adds a section; `made` is how many the package has had (libuci's
    /// `n_section`, which names an anonymous one).
    fn add_section(&mut self, stype: &str, wanted: Option<&str>, made: usize) {
        let named = wanted.filter(|n| !n.is_empty());
        let hash = djbhash(None, stype) % (1 << 16);
        let anonymous = named.is_none();
        let name = named.map_or_else(|| format!("cfg{made:02x}{hash:04x}"), str::to_owned);
        self.sections.push(Section {
            name,
            stype: stype.to_owned(),
            anonymous,
            options: Vec::new(),
        });
    }

    /// Parses a config file's text as libuci does, as strictly: what
    /// libuci refuses (a bad name, an option before any section, a section
    /// given again with another type, an unknown command, a quote left
    /// open) refuses the whole file, as ucode's cursor then reads nothing.
    ///
    /// # Errors
    /// libuci's reason.
    pub fn parse(name: &str, text: &str) -> Result<Self, &'static str> {
        let mut p = Self {
            name: name.to_owned(),
            sections: Vec::new(),
        };
        let mut current: Option<usize> = None;
        let mut made: usize = 0;
        for line in logical_lines(text) {
            for command in split_commands(&line)? {
                let Some((word, args)) = command.split_first() else {
                    continue;
                };
                match word.as_str() {
                    "package" => match args {
                        [pkg] if valid_str(pkg, true, true) => {}
                        [] => return Err("package without name"),
                        [_] => return Err("invalid character in name field"),
                        _ => return Err("too many arguments"),
                    },
                    "config" => {
                        let (stype, section_name) = match args {
                            [t] => (t, None),
                            [t, n] => (t, Some(n.as_str()).filter(|n| !n.is_empty())),
                            [] => return Err("insufficient arguments"),
                            _ => return Err("too many arguments"),
                        };
                        if !valid_str(stype, false, false) {
                            return Err("invalid character in type field");
                        }
                        if section_name.is_some_and(|n| !valid_str(n, true, false)) {
                            return Err("invalid character in name field");
                        }
                        // a named section given again: its options carry on
                        let again =
                            section_name.and_then(|n| p.sections.iter().position(|s| s.name == n));
                        if let Some(i) = again {
                            if p.sections.get(i).is_some_and(|s| &s.stype != stype) {
                                return Err(
                                    "section of different type overwrites prior section with same name",
                                );
                            }
                            current = Some(i);
                        } else {
                            made = made.saturating_add(1);
                            p.add_section(stype, section_name, made);
                            current = p.sections.len().checked_sub(1);
                        }
                    }
                    "option" | "list" => {
                        let section = current
                            .and_then(|i| p.sections.get_mut(i))
                            .ok_or("option/list command found before the first section")?;
                        let (opt, value) = match args {
                            [o] => (o, ""),
                            [o, v] => (o, v.as_str()),
                            [] => return Err("insufficient arguments"),
                            _ => return Err("too many arguments"),
                        };
                        if !valid_str(opt, true, false) {
                            return Err("invalid character in name field");
                        }
                        if word == "list" {
                            section.add_list(opt, value);
                        } else {
                            section.set_unless_empty(opt, value);
                        }
                    }
                    _ => return Err("invalid command"),
                }
            }
        }
        Ok(p)
    }

    /// Applies a saved-changes file (`/tmp/.uci/<package>`), line by line;
    /// lines it can't read are skipped, as libuci skips them.
    pub fn apply_delta(&mut self, text: &str) {
        for line in logical_lines(text) {
            let Some(arg) = split_commands(&line)
                .ok()
                .and_then(|c| c.into_iter().next())
                .and_then(|c| c.into_iter().next())
            else {
                continue;
            };
            let (cmd, rest) = match arg.chars().next() {
                Some(c @ ('+' | '-' | '@' | '^' | '|' | '~')) => {
                    (Some(c), arg.get(1..).unwrap_or_default())
                }
                _ => (None, arg.as_str()),
            };
            let (path, value) = match rest.split_once('=') {
                Some((p, v)) => (p, Some(v)),
                None => (rest, None),
            };
            let mut parts = path.splitn(3, '.');
            let (Some(pkg), Some(section)) = (parts.next(), parts.next()) else {
                continue;
            };
            if pkg != self.name {
                continue;
            }
            let option = parts.next();
            // libuci refuses @type[N] in a delta line
            if section.starts_with('@') {
                continue;
            }
            self.apply_one(cmd, section, option, value);
        }
    }

    fn apply_one(
        &mut self,
        cmd: Option<char>,
        section: &str,
        option: Option<&str>,
        value: Option<&str>,
    ) {
        match (cmd, option, value) {
            (Some('-'), None, _) => self.sections.retain(|s| s.name != section),
            (Some('-'), Some(opt), _) => {
                if let Some(s) = self.section_mut(section) {
                    s.options.retain(|(n, _)| n != opt);
                }
            }
            // a section's type set empty deletes it, as libuci's uci_set
            (None, None, Some("")) => self.sections.retain(|s| s.name != section),
            (Some('+') | None, None, Some(stype)) => {
                if let Some(s) = self.section_mut(section) {
                    stype.clone_into(&mut s.stype);
                } else {
                    let made = self.sections.len().saturating_add(1);
                    self.add_section(stype, Some(section), made);
                    if cmd == Some('+')
                        && let Some(s) = self.sections.last_mut()
                    {
                        s.anonymous = true;
                    }
                }
            }
            (None, Some(opt), Some(v)) => {
                if let Some(s) = self.section_mut(section) {
                    s.set_or_delete(opt, v);
                }
            }
            (Some('|'), Some(opt), Some(v)) => {
                if let Some(s) = self.section_mut(section) {
                    s.add_list(opt, v);
                }
            }
            (Some('~'), Some(opt), Some(v)) => {
                if let Some(s) = self.section_mut(section)
                    && let Some((_, UciValue::List(l))) =
                        s.options.iter_mut().find(|(n, _)| n == opt)
                {
                    l.retain(|x| x != v);
                }
            }
            (Some('@'), None, Some(new)) => {
                if let Some(s) = self.section_mut(section) {
                    new.clone_into(&mut s.name);
                    s.anonymous = false;
                }
            }
            (Some('@'), Some(opt), Some(new)) => {
                if let Some(s) = self.section_mut(section)
                    && let Some((n, _)) = s.options.iter_mut().find(|(n, _)| n == opt)
                {
                    new.clone_into(n);
                }
            }
            (Some('^'), None, Some(pos)) => {
                if let (Some(from), Ok(to)) = (
                    self.sections.iter().position(|s| s.name == section),
                    pos.parse::<usize>(),
                ) {
                    let s = self.sections.remove(from);
                    let to = to.min(self.sections.len());
                    self.sections.insert(to, s);
                }
            }
            _ => {}
        }
    }
}

/// Lines with libuci's line continuations joined (an unescaped trailing
/// backslash outside quotes/comments, or a quote left open, carries on).
fn logical_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut acc = String::new();
    for raw in text.split('\n') {
        acc.push_str(raw);
        let (in_quote, in_comment) = scan_quote_state(&acc);
        let trailing_bs = acc.bytes().rev().take_while(|&b| b == b'\\').count();
        let line_cont = !in_quote && !in_comment && trailing_bs % 2 == 1;
        if in_quote || line_cont {
            if line_cont {
                let _: Option<char> = acc.pop();
            } else {
                acc.push('\n');
            }
            continue;
        }
        out.push(std::mem::take(&mut acc));
    }
    if !acc.is_empty() {
        out.push(acc);
    }
    out
}

/// Returns `(ends_in_open_quote, ends_in_comment)`.
fn scan_quote_state(s: &str) -> (bool, bool) {
    let mut quote: Option<char> = None;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, '#') => return (false, true),
            (None | Some('"'), '\\') => drop(chars.next()),
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            _ => {}
        }
    }
    (quote.is_some(), false)
}

/// A line's commands (split at `;` outside quotes), each its words, with
/// libuci's quoting: `'…'` literal, `"…"` and bare words with `\x` → `x`,
/// `#` to the end a comment, adjacent quoted parts joined.
fn split_commands(line: &str) -> Result<Vec<Vec<String>>, &'static str> {
    let mut commands = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                let mut closed = false;
                for q in chars.by_ref() {
                    if q == '\'' {
                        closed = true;
                        break;
                    }
                    word.push(q);
                }
                if !closed {
                    return Err("EOF with unterminated '");
                }
            }
            '"' => {
                in_word = true;
                let mut closed = false;
                while let Some(q) = chars.next() {
                    match q {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '\\' => {
                            if let Some(n) = chars.next() {
                                word.push(n);
                            }
                        }
                        _ => word.push(q),
                    }
                }
                if !closed {
                    return Err("EOF with unterminated \"");
                }
            }
            '\\' => {
                in_word = true;
                if let Some(n) = chars.next() {
                    word.push(n);
                }
            }
            '#' if !in_word => break,
            ';' => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
                commands.push(std::mem::take(&mut words));
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    if !words.is_empty() {
        commands.push(words);
    }
    Ok(commands)
}

/// libuci's `uci_validate_str`: letters, digits and `_` (and `-` in a
/// package name); anything printable when it isn't a name.
fn valid_str(s: &str, name: bool, package: bool) -> bool {
    !s.is_empty()
        && s.bytes().all(|c| {
            c.is_ascii_alphanumeric()
                || c == b'_'
                || (c == b'-' && package)
                || (!name && (33..=126).contains(&c))
        })
}

/// Reads configs under a root, as a fresh ucode `cursor()` does.
#[derive(Debug, Clone, Default)]
pub struct Uci {
    root: Root,
}

impl Uci {
    /// Configs under `root` (`/` on the router).
    pub const fn new(root: Root) -> Self {
        Self { root }
    }

    /// A config with its saved changes, `None` when there is no such file.
    ///
    /// # Errors
    /// The file exists but can't be read, or libuci would refuse it
    /// (`InvalidData`: ucode's cursor reads nothing from it then).
    pub fn load(&self, package: &str) -> io::Result<Option<Package>> {
        if package.is_empty() || package.contains(['/', '.']) {
            return Ok(None);
        }
        let Some(text) = self.root.read(format!("{CONFDIR}/{package}"))? else {
            return Ok(None);
        };
        let mut p = Package::parse(package, &text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{CONFDIR}/{package}: {e}"),
            )
        })?;
        if let Some(delta) = self.root.read(format!("{SAVEDIR}/{package}"))? {
            p.apply_delta(&delta);
        }
        Ok(Some(p))
    }

    /// One option's text (`uci get`), `None` for none.
    pub fn get_str(&self, package: &str, section: &str, option: &str) -> Option<String> {
        self.load(package)
            .ok()
            .flatten()?
            .get_str(section, option)
            .map(str::to_owned)
    }
}

/// Changes for libuci to make: lines for `uci batch`, each value quoted as
/// libuci reads it back, then `commit` of the packages touched.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Batch {
    lines: Vec<String>,
    packages: Vec<String>,
}

/// `'value'`, with `'` written as `'\''`.
fn quote(value: &str) -> String {
    let mut s = String::with_capacity(value.len().saturating_add(2));
    s.push('\'');
    for c in value.chars() {
        if c == '\'' {
            s.push_str("'\\''");
        } else {
            s.push(c);
        }
    }
    s.push('\'');
    s
}

/// Whether a name is one libuci takes (`[A-Za-z0-9_]`; `@` lookups too).
fn valid_path_part(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'@' | b'[' | b']'))
}

impl Batch {
    /// No changes.
    pub fn new() -> Self {
        Self::default()
    }

    fn touch(&mut self, package: &str) {
        if !self.packages.iter().any(|p| p == package) {
            self.packages.push(package.to_owned());
        }
    }

    fn path(package: &str, section: &str, option: Option<&str>) -> Option<String> {
        if !valid_path_part(package)
            || !valid_path_part(section)
            || !option.is_none_or(valid_path_part)
        {
            return None;
        }
        Some(option.map_or_else(
            || format!("{package}.{section}"),
            |o| format!("{package}.{section}.{o}"),
        ))
    }

    fn push(&mut self, package: &str, line: Option<String>) -> &mut Self {
        if let Some(line) = line {
            self.touch(package);
            self.lines.push(line);
        }
        self
    }

    /// `set package.section.option='value'` (a name it can't hold is
    /// left out).
    pub fn set(&mut self, package: &str, section: &str, option: &str, value: &str) -> &mut Self {
        let line =
            Self::path(package, section, Some(option)).map(|p| format!("set {p}={}", quote(value)));
        self.push(package, line)
    }

    /// `set package.section=type`: a named section.
    pub fn section(&mut self, package: &str, section: &str, stype: &str) -> &mut Self {
        let line = Self::path(package, section, None)
            .filter(|_| valid_path_part(stype))
            .map(|p| format!("set {p}={stype}"));
        self.push(package, line)
    }

    /// A list option set whole (deleted, then each value added).
    pub fn set_list(
        &mut self,
        package: &str,
        section: &str,
        option: &str,
        values: &[String],
    ) -> &mut Self {
        let Some(p) = Self::path(package, section, Some(option)) else {
            return self;
        };
        let _ = self.push(package, Some(format!("delete {p}")));
        for v in values {
            let line = format!("add_list {p}={}", quote(v));
            self.lines.push(line);
        }
        self
    }

    /// A list option set as ucode's cursor `set(…, [values])` sets it
    /// (checked in the VM): two values or more in the option's place
    /// (`set` of the first, `add_list` of the rest), one value as a list at
    /// the section's end (`delete` of the option when it's `present`, as
    /// ucode deletes only one that's there, then `add_list`). No values:
    /// deleted.
    pub fn set_list_as_ucode(
        &mut self,
        package: &str,
        section: &str,
        option: &str,
        values: &[String],
        present: bool,
    ) -> &mut Self {
        let Some(p) = Self::path(package, section, Some(option)) else {
            return self;
        };
        match values {
            [] => self.push(package, Some(format!("delete {p}"))),
            [only] if !present => self.push(package, Some(format!("add_list {p}={}", quote(only)))),
            [_] => self.set_list(package, section, option, values),
            [first, rest @ ..] => {
                let _ = self.push(package, Some(format!("set {p}={}", quote(first))));
                for v in rest {
                    self.lines.push(format!("add_list {p}={}", quote(v)));
                }
                self
            }
        }
    }

    /// `delete package.section[.option]`.
    pub fn delete(&mut self, package: &str, section: &str, option: Option<&str>) -> &mut Self {
        let line = Self::path(package, section, option).map(|p| format!("delete {p}"));
        self.push(package, line)
    }

    /// `add_list package.section.option='value'`.
    pub fn add_list(
        &mut self,
        package: &str,
        section: &str,
        option: &str,
        value: &str,
    ) -> &mut Self {
        let line = Self::path(package, section, Some(option))
            .map(|p| format!("add_list {p}={}", quote(value)));
        self.push(package, line)
    }

    /// `commit package` too, with nothing changed in it (libuci writes it
    /// again, with any changes others saved).
    pub fn commit(&mut self, package: &str) -> &mut Self {
        if valid_path_part(package) {
            self.touch(package);
        }
        self
    }

    /// The `uci batch` script, `commit`s included.
    pub fn script(&self) -> String {
        let mut s = String::new();
        for l in &self.lines {
            s.push_str(l);
            s.push('\n');
        }
        for p in &self.packages {
            // writing to a String can't fail
            writeln!(s, "commit {p}").unwrap_or(());
        }
        s
    }

    /// Whether there's nothing to do.
    pub const fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.packages.is_empty()
    }

    /// Makes the changes and commits them, through `/sbin/uci batch`.
    ///
    /// # Errors
    /// `uci` couldn't be run, or it reported an error.
    pub async fn apply(&self, runner: &impl Runner) -> io::Result<()> {
        self.apply_with_timeout(runner, Duration::from_secs(10))
            .await
    }

    async fn apply_with_timeout(&self, runner: &impl Runner, timeout: Duration) -> io::Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        let out = runner
            .run(
                Cmd::new("/sbin/uci")
                    .arg("batch")
                    .stdin(self.script())
                    .timeout(timeout),
            )
            .await?;
        if out.success() && out.stderr.is_empty() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "uci batch: {}",
                out.stderr_text().trim()
            )))
        }
    }
}

/// ucode's `cursor()` for a program that changes configs.
///
/// It reads configs as [`Uci`] does (saved changes included), keeps the
/// changes made through it in memory so it reads them back as a cursor
/// does, and records each as the libuci call ucode made for it, for
/// [`Cursor::commit`] to make through `uci batch`. What ucode's cursor
/// refuses (a section that isn't there, an empty list, a config with no
/// file) changes nothing and gives `false`. Checked against ucode
/// 2026.01.16's `set`, `delete` and `changes()` in the QEMU VM.
#[derive(Debug, Clone, Default)]
pub struct Cursor {
    uci: Uci,
    loaded: Vec<(String, Option<Package>)>,
    batch: Batch,
}

impl Cursor {
    /// A cursor on the configs under `root`.
    pub fn new(root: Root) -> Self {
        Self {
            uci: Uci::new(root),
            loaded: Vec::new(),
            batch: Batch::new(),
        }
    }

    /// The package as this cursor has it (loaded the first time; a config
    /// libuci refuses reads as none).
    pub fn package(&mut self, name: &str) -> Option<&Package> {
        self.package_mut(name).map(|p| &*p)
    }

    fn package_mut(&mut self, name: &str) -> Option<&mut Package> {
        let at = if let Some(i) = self.loaded.iter().position(|(n, _)| n == name) {
            i
        } else {
            let p = self.uci.load(name).ok().flatten();
            self.loaded.push((name.to_owned(), p));
            self.loaded.len().saturating_sub(1)
        };
        self.loaded.get_mut(at).and_then(|(_, p)| p.as_mut())
    }

    /// `get_all(package, section)`.
    pub fn section(&mut self, package: &str, section: &str) -> Option<Section> {
        self.package(package)?.section(section).cloned()
    }

    /// `get(package, section)`: its type.
    pub fn section_type(&mut self, package: &str, section: &str) -> Option<String> {
        self.package(package)?
            .section(section)
            .map(|s| s.stype.clone())
    }

    /// `get(package, section, option)`.
    pub fn get(&mut self, package: &str, section: &str, option: &str) -> Option<UciValue> {
        self.package(package)?.get(section, option).cloned()
    }

    /// `foreach(package, type, ...)`'s sections, in order.
    pub fn of_type(&mut self, package: &str, stype: &str) -> Vec<Section> {
        self.package(package).map_or_else(Vec::new, |p| {
            p.of_type(stype).map(|(_, s)| s.clone()).collect()
        })
    }

    /// `set(package, section, type)`: a named section made, or its type
    /// changed.
    pub fn set_type(&mut self, package: &str, section: &str, stype: &str) -> bool {
        if stype.is_empty() || Batch::path(package, section, None).is_none() {
            return false;
        }
        let Some(p) = self.package_mut(package) else {
            return false;
        };
        p.apply_one(None, section, None, Some(stype));
        let _ = self.batch.section(package, section, stype);
        true
    }

    /// `set(package, section, option, value)` for a single value: an empty
    /// one deletes the option (nothing, where there's none).
    pub fn set(&mut self, package: &str, section: &str, option: &str, value: &str) -> bool {
        if Batch::path(package, section, Some(option)).is_none() {
            return false;
        }
        let Some(s) = self
            .package_mut(package)
            .and_then(|p| p.section_mut(section))
        else {
            return false;
        };
        let had = s.get(option).is_some();
        if value.is_empty() && !had {
            return true;
        }
        s.set_or_delete(option, value);
        let _ = if value.is_empty() {
            self.batch.delete(package, section, Some(option))
        } else {
            self.batch.set(package, section, option, value)
        };
        true
    }

    /// `set(package, section, option, [ values ])`, as ucode does it. One
    /// value: the option deleted and made again as a list of it (so it
    /// moves to the section's end). More: the first set where the option
    /// is (an empty one deletes it, or is added where there was none), the
    /// rest added to the list. An empty list is refused.
    pub fn set_list(
        &mut self,
        package: &str,
        section: &str,
        option: &str,
        values: &[String],
    ) -> bool {
        let Some((first, rest)) = values.split_first() else {
            return false;
        };
        if Batch::path(package, section, Some(option)).is_none() {
            return false;
        }
        let Some(s) = self
            .package_mut(package)
            .and_then(|p| p.section_mut(section))
        else {
            return false;
        };
        if rest.is_empty() {
            if s.get(option).is_some() {
                s.options.retain(|(n, _)| n != option);
                let _ = self.batch.delete(package, section, Some(option));
            }
            if let Some(sec) = self
                .package_mut(package)
                .and_then(|p| p.section_mut(section))
            {
                sec.add_list(option, first);
            }
            let _ = self.batch.add_list(package, section, option, first);
            return true;
        }
        if s.get(option).is_some() {
            s.set_or_delete(option, first);
            let _ = if first.is_empty() {
                self.batch.delete(package, section, Some(option))
            } else {
                self.batch.set(package, section, option, first)
            };
        } else if first.is_empty() {
            s.add_list(option, first);
            let _ = self.batch.add_list(package, section, option, first);
        } else {
            s.set_or_delete(option, first);
            let _ = self.batch.set(package, section, option, first);
        }
        for v in rest {
            if let Some(sec) = self
                .package_mut(package)
                .and_then(|p| p.section_mut(section))
            {
                sec.add_list(option, v);
            }
            let _ = self.batch.add_list(package, section, option, v);
        }
        true
    }

    /// `set(...)` with either kind of value.
    pub fn set_value(
        &mut self,
        package: &str,
        section: &str,
        option: &str,
        value: &UciValue,
    ) -> bool {
        match value {
            UciValue::Single(v) => self.set(package, section, option, v),
            UciValue::List(l) => self.set_list(package, section, option, l),
        }
    }

    /// `delete(package, section[, option])`; `false` when it isn't there.
    pub fn delete(&mut self, package: &str, section: &str, option: Option<&str>) -> bool {
        if Batch::path(package, section, option).is_none() {
            return false;
        }
        let Some(p) = self.package_mut(package) else {
            return false;
        };
        let Some(resolved) = p
            .section(section)
            .filter(|s| option.is_none_or(|o| s.get(o).is_some()))
            .map(|s| s.name.clone())
        else {
            return false;
        };
        p.apply_one(Some('-'), &resolved, option, None);
        let _ = self.batch.delete(package, section, option);
        true
    }

    /// The `uci batch` script the changes so far make (with `commit`s).
    pub fn script(&self) -> String {
        self.batch.script()
    }

    /// `commit()` of each of `packages` (whether changed or not), with the
    /// changes made through this cursor, through `/sbin/uci batch`.
    ///
    /// # Errors
    /// `uci` couldn't be run, or it reported an error.
    pub async fn commit(&mut self, packages: &[&str], runner: &impl Runner) -> io::Result<()> {
        for p in packages {
            let _ = self.batch.commit(p);
        }
        if self.batch.packages.is_empty() {
            self.batch = Batch::new();
            return Ok(());
        }
        self.batch
            .apply_with_timeout(runner, Duration::from_secs(30))
            .await?;
        self.batch = Batch::new();
        Ok(())
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;
    use serde_json::json;

    /// ucode's cursor in the VM, on this file and these calls, recorded
    /// `set l m, list-add l n, remove s2, list-add s2 n, set new m,
    /// list-add new n, list-add s3 k, set s1 x2` and read back the options
    /// in this order.
    /// ucode's cursor in the VM, one value each: `list-add m1 x, remove s1,
    /// list-add s1 x, remove l1, list-add l1 z, remove l2, list-add l2 p,
    /// remove s2, list-add s2 z`, all lists, in that order.
    #[test]
    fn lists_set_as_ucode_sets_them() {
        let mut b = Batch::new();
        let two = ["debl".to_owned(), "it's".to_owned()];
        let _ = b
            .set_list_as_ucode("banip", "global", "ban_feed", &two, true)
            .set_list_as_ucode("banip", "global", "ban_country", &["de".into()], true)
            .set_list_as_ucode("banip", "global", "ban_region", &["RIPE".into()], false)
            .set_list_as_ucode("banip", "global", "ban_asn", &[], true)
            .set_list_as_ucode("banip", "global", "bad name", &["x".into()], true);
        assert_eq!(
            b.script(),
            "set banip.global.ban_feed='debl'\nadd_list banip.global.ban_feed='it'\\''s'\n\
             delete banip.global.ban_country\nadd_list banip.global.ban_country='de'\n\
             add_list banip.global.ban_region='RIPE'\n\
             delete banip.global.ban_asn\ncommit banip\n"
        );
    }

    #[test]
    fn cursor_one_value_lists_as_ucode() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("etc/config")).unwrap();
        std::fs::write(
            dir.path().join("etc/config/uctest"),
            "config thing 'a'\n\toption s1 'x'\n\tlist l1 'p'\n\tlist l2 'p'\n\tlist l2 'q'\n\toption s2 'y'\n",
        )
        .unwrap();
        let mut c = Cursor::new(Root::at(dir.path()));
        for (o, v) in [
            ("m1", "x"),
            ("s1", "x"),
            ("l1", "z"),
            ("l2", "p"),
            ("s2", "z"),
        ] {
            assert!(c.set_list("uctest", "a", o, &[v.to_owned()]));
        }
        assert_eq!(
            c.section("uctest", "a").unwrap().to_ucode(None),
            json!({ ".anonymous": false, ".type": "thing", ".name": "a",
                "m1": [ "x" ], "s1": [ "x" ], "l1": [ "z" ], "l2": [ "p" ], "s2": [ "z" ] })
        );
        assert_eq!(
            c.script(),
            "add_list uctest.a.m1='x'\ndelete uctest.a.s1\nadd_list uctest.a.s1='x'\n\
             delete uctest.a.l1\nadd_list uctest.a.l1='z'\ndelete uctest.a.l2\nadd_list uctest.a.l2='p'\n\
             delete uctest.a.s2\nadd_list uctest.a.s2='z'\ncommit uctest\n"
        );
    }

    #[test]
    fn cursor_changes_as_ucode() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("etc/config")).unwrap();
        std::fs::write(
            dir.path().join("etc/config/uctest"),
            "config thing 'a'\n\toption s1 'x'\n\tlist l 'p'\n\tlist l 'q'\n\toption s2 'y'\n\toption s3 'z'\n\toption last 'w'\n",
        )
        .unwrap();
        let mut c = Cursor::new(Root::at(dir.path()));
        let l = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(c.set_list("uctest", "a", "l", &l(&["m", "n"])));
        assert!(c.set_list("uctest", "a", "s2", &l(&["", "n"])));
        assert!(c.set_list("uctest", "a", "new", &l(&["m", "n"])));
        assert!(c.set_list("uctest", "a", "s3", &l(&["z", "k"])));
        assert!(c.set("uctest", "a", "s1", "x2"));
        // what ucode refused
        assert!(!c.set_list("uctest", "a", "l", &[]));
        assert!(!c.set("uctest", "zz", "o", "v"));
        assert!(!c.delete("uctest", "a", Some("nope")));
        assert!(!c.delete("uctest", "zz", None));
        assert!(c.set("uctest", "a", "nope2", ""));
        let a = c.section("uctest", "a").unwrap();
        assert_eq!(
            a.to_ucode(None),
            json!({ ".anonymous": false, ".type": "thing", ".name": "a", "s1": "x2",
                "l": [ "m", "n" ], "s3": [ "z", "k" ], "last": "w", "s2": [ "n" ], "new": [ "m", "n" ] })
        );
        // `set s3 z` (it was z already) records nothing in libuci; the
        // batch's own `set` of it changes nothing either
        assert_eq!(
            c.script(),
            "set uctest.a.l='m'\nadd_list uctest.a.l='n'\ndelete uctest.a.s2\nadd_list uctest.a.s2='n'\n\
             set uctest.a.new='m'\nadd_list uctest.a.new='n'\nset uctest.a.s3='z'\nadd_list uctest.a.s3='k'\n\
             set uctest.a.s1='x2'\ncommit uctest\n"
        );
    }

    const NETWORK: &str = "
config interface 'loopback'
\toption device 'lo'
\toption proto 'static'
\tlist ipaddr '127.0.0.1/8'

config globals 'globals'
\toption ula_prefix 'fd12:3456::/48' # a comment

config device
\toption name 'br-lan'
\toption type bridge
\tlist ports 'lan1'
\tlist ports \"lan2\"

config device
\toption name \"it's \\\"quoted\\\"\"
";

    #[test]
    fn parses_as_libuci() {
        let p = Package::parse("network", NETWORK).unwrap();
        assert_eq!(p.sections.len(), 4);
        assert_eq!(p.get_str("loopback", "device"), Some("lo"));
        assert_eq!(
            p.get("loopback", "ipaddr"),
            Some(&UciValue::List(vec!["127.0.0.1/8".into()]))
        );
        assert_eq!(p.get_str("globals", "ula_prefix"), Some("fd12:3456::/48"));
        let dev = p.section("@device[0]").unwrap();
        assert!(dev.anonymous);
        assert_eq!(dev.get_str("type"), Some("bridge"));
        assert_eq!(
            dev.get("ports"),
            Some(&UciValue::List(vec!["lan1".into(), "lan2".into()]))
        );
        assert_eq!(
            p.section("@device[-1]").and_then(|s| s.get_str("name")),
            Some("it's \"quoted\"")
        );
        assert!(p.section("@device[2]").is_none());
    }

    #[test]
    fn names_anonymous_sections_as_libuci() {
        // libuci: cfg + the section count when made (%02x) + djbhash(type) % 65536
        let p = Package::parse("network", NETWORK).unwrap();
        let names: Vec<&str> = p.sections.iter().map(|s| s.name.as_str()).collect();
        let h = djbhash(None, "device") % 65536;
        assert_eq!(
            names,
            vec![
                "loopback".to_owned(),
                "globals".to_owned(),
                format!("cfg03{h:04x}"),
                format!("cfg04{h:04x}")
            ]
        );
    }

    #[test]
    fn ucode_section_objects() {
        let p = Package::parse("network", NETWORK).unwrap();
        let lo = p.section("loopback").unwrap().to_ucode(Some(0));
        assert_eq!(
            lo,
            json!({".anonymous": false, ".type": "interface", ".name": "loopback", ".index": 0,
                   "device": "lo", "proto": "static", "ipaddr": ["127.0.0.1/8"]})
        );
        assert_eq!(
            p.of_type("device").map(|(i, _)| i).collect::<Vec<_>>(),
            vec![2, 3]
        );
    }

    #[test]
    fn empty_values_do_nothing_but_list_items() {
        let p = Package::parse(
            "x",
            "config a 'a'\n\toption o 'v'\n\toption o ''\n\toption e ''\n\tlist l ''\n",
        )
        .unwrap();
        let a = p.section("a").unwrap();
        // libuci in the VM: `option o ''` after `option o 'v'` leaves 'v'
        assert_eq!(a.get_str("o"), Some("v"));
        assert_eq!(a.get("e"), None);
        assert_eq!(a.get("l"), Some(&UciValue::List(vec![String::new()])));
    }

    #[test]
    fn refuses_what_libuci_refuses() {
        for bad in [
            "option x 'y'\n",
            "config a 'one'\nconfig b 'one'\n",
            "config a 'bad-name'\n",
            "config a 'one'\n\toption bad-name 'x'\n",
            "config a 'one'\n\toption x 'y' 'z'\n",
            "config\n",
            "bogus line\n",
            "config a 'one'\n\toption x 'open\n",
        ] {
            assert!(Package::parse("x", bad).is_err(), "{bad:?}");
        }
        assert!(
            Package::parse(
                "x",
                "# only a comment\n\nconfig t-y_pe\nconfig a 'one'\nconfig a 'one'\n"
            )
            .is_ok()
        );
    }

    #[test]
    fn applies_saved_changes() {
        let mut p = Package::parse("network", NETWORK).unwrap();
        p.apply_delta(
            "network.loopback.proto='dhcp'\n-network.globals\n|network.loopback.ipaddr='::1/128'\n\
             +network.newsec=device\nnetwork.newsec.name='x'\nother.a.b='c'\n",
        );
        assert_eq!(p.get_str("loopback", "proto"), Some("dhcp"));
        assert!(p.section("globals").is_none());
        assert_eq!(
            p.get("loopback", "ipaddr"),
            Some(&UciValue::List(vec![
                "127.0.0.1/8".into(),
                "::1/128".into()
            ]))
        );
        assert!(
            p.section("newsec")
                .is_some_and(|s| s.anonymous && s.get_str("name") == Some("x"))
        );
    }

    #[test]
    fn batch_quotes_values() {
        let mut b = Batch::new();
        let _ = b
            .set("milkflint", "logs", "note", "it's; rm -rf /")
            .set_list(
                "dhcp",
                "@dnsmasq[0]",
                "server",
                &["1.1.1.1".into(), "9.9.9.9".into()],
            )
            .delete("milkflint", "old", None)
            .set("bad.pkg", "x", "y", "ignored")
            .set("milkflint", "x y", "z", "ignored");
        assert_eq!(
            b.script(),
            "set milkflint.logs.note='it'\\''s; rm -rf /'\ndelete dhcp.@dnsmasq[0].server\n\
             add_list dhcp.@dnsmasq[0].server='1.1.1.1'\nadd_list dhcp.@dnsmasq[0].server='9.9.9.9'\n\
             delete milkflint.old\ncommit milkflint\ncommit dhcp\n"
        );
    }

    #[test]
    fn loads_with_saved_changes_from_a_root() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path(CONFDIR))?;
        std::fs::create_dir_all(root.path(SAVEDIR))?;
        std::fs::write(
            root.path("/etc/config/milkflint"),
            "config logs 'logs'\n\toption wifi '0'\n",
        )?;
        std::fs::write(
            root.path("/tmp/.uci/milkflint"),
            "milkflint.logs.wifi='1'\n",
        )?;
        let uci = Uci::new(root);
        assert_eq!(
            uci.get_str("milkflint", "logs", "wifi").as_deref(),
            Some("1")
        );
        assert_eq!(uci.load("nope")?, None);
        assert_eq!(uci.load("../etc")?, None);
        Ok(())
    }
}
