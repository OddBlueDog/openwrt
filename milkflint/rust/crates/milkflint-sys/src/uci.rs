//! UCI config as libuci reads it, and ucode's `uci` module shows it.
//!
//! Reading is native: `/etc/config/<package>` parsed as libuci parses it
//! (`uci/file.c`: quotes, backslashes, `#` comments, `;`), anonymous
//! sections named as libuci names them (`cfg` + their place, two hex digits
//! or more, + a hash of their type, four: `uci/list.c` `uci_fixup_section`),
//! then the changes saved but not committed (`/tmp/.uci/<package>`,
//! `uci/delta.c`) on top. [`Section::to_ucode`] is ucode's section object
//! for one section (`.anonymous`, `.type`, `.name`, then the options).
//!
//! Writing goes through `/sbin/uci batch` (libuci itself, its locking and
//! its file format), never a shell: see [`Batch`]. Checked against libuci
//! 2025.12.02 and ucode 2026.01.16 in the QEMU VM.

mod batch;
mod cursor;
pub mod fake;

use std::io;

use serde_json::{Map, Value};

use crate::root::Root;

pub use batch::Batch;
pub use cursor::Cursor;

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

/// `/etc/config/<package>` with its saved changes, `None` when it's missing
/// or doesn't parse (ask [`Uci::load`] where the two differ).
pub fn load(root: &Root, package: &str) -> Option<Package> {
    Uci::new(root.clone()).load(package).ok().flatten()
}

/// Why the first of `packages` that can't be read can't (a mistake made
/// editing it by hand); a missing one is none of these.
///
/// What [`load`] makes of such a file is that everything in it is off: a
/// feature asks this first, and leaves what it runs alone.
pub fn unreadable(root: &Root, packages: &[&str]) -> Option<io::Error> {
    let uci = Uci::new(root.clone());
    packages.iter().find_map(|p| uci.load(p).err())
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

/// A list's items as an init script's `config_list_foreach` walks them:
/// none for one written as an option, which it passes over.
pub fn list_items(v: Option<&UciValue>) -> &[String] {
    match v {
        Some(UciValue::List(l)) => l,
        _ => &[],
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

    /// ucode's section object.
    pub fn to_ucode(&self) -> Value {
        let mut m = Map::new();
        drop(m.insert(".anonymous".into(), Value::Bool(self.anonymous)));
        drop(m.insert(".type".into(), Value::String(self.stype.clone())));
        drop(m.insert(".name".into(), Value::String(self.name.clone())));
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
        self.sections.get(self.section_index(name)?)
    }

    fn section_index(&self, name: &str) -> Option<usize> {
        if name.starts_with('@') {
            let (stype, n) = selector(name)?;
            let mut matching = self
                .sections
                .iter()
                .enumerate()
                .filter(|(_, s)| stype.is_empty() || s.stype == stype);
            let at = usize::try_from(n.unsigned_abs()).ok()?;
            let (i, _) = if n < 0 {
                matching.nth_back(at.checked_sub(1)?)?
            } else {
                matching.nth(at)?
            };
            return Some(i);
        }
        self.sections.iter().position(|s| s.name == name)
    }

    fn section_mut(&mut self, name: &str) -> Option<&mut Section> {
        let i = self.section_index(name)?;
        self.sections.get_mut(i)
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
                    "p" | "package" => match args {
                        [pkg] if valid_str(pkg, true, true) => {}
                        [] => return Err("package without name"),
                        [_] => return Err("invalid character in name field"),
                        _ => return Err("too many arguments"),
                    },
                    "c" | "config" => {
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
                    "o" | "option" | "l" | "list" => {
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
                        if matches!(word.as_str(), "l" | "list") {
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
            // Saved changes name the resolved section. No @type[N] or
            // malformed names, even for an option or a rename target.
            if !valid_str(section, true, false)
                || option.is_some_and(|o| !valid_str(o, true, false))
                || value.is_some_and(|v| !valid_text(v))
                || (cmd == Some('@') && !value.is_some_and(|v| valid_str(v, true, false)))
                || (matches!(cmd, None | Some('+'))
                    && option.is_none()
                    && value.is_some_and(|v| !v.is_empty() && !valid_str(v, false, false)))
            {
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
            (Some('-'), Some(opt), index) => {
                if let Some(s) = self.section_mut(section) {
                    if let Some(at) = index.filter(|v| !v.is_empty())
                        && let Some((_, UciValue::List(items))) =
                            s.options.iter_mut().find(|(n, _)| n == opt)
                    {
                        // uci delete pkg.section.option=N removes just the
                        // Nth item. libuci's sscanf takes a decimal prefix.
                        if let Some(i) =
                            milkflint_core::uc::int_text(at).and_then(|v| usize::try_from(v).ok())
                            && i < items.len()
                        {
                            drop(items.remove(i));
                        }
                    } else {
                        s.options.retain(|(n, _)| n != opt);
                    }
                }
            }
            // a section's type set empty deletes it, as libuci's uci_set
            (None, None, Some("")) => self.sections.retain(|s| s.name != section),
            (Some('+') | None, None, Some(stype)) => {
                if let Some(s) = self.section_mut(section) {
                    // libuci allocates a replacement named section when
                    // the new type does not fit the old type's storage.
                    if s.stype.len() != stype.len() {
                        s.anonymous = false;
                    }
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

/// Join continued lines and drop comments. A backslash quotes the next
/// character (a newline disappears) everywhere except inside single quotes.
fn logical_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut acc = String::new();
    let mut quote = None;
    'lines: for raw in text.split_inclusive('\n') {
        let mut chars = raw.chars();
        while let Some(c) = chars.next() {
            match (quote, c) {
                (None, '#' | '\n') => break,
                (None | Some('"'), '\\') => {
                    if matches!(chars.as_str(), "\n" | "\r\n") {
                        continue 'lines;
                    }
                    // Keep the escape for split_commands.
                    acc.push(c);
                    acc.extend(chars.next());
                    continue;
                }
                (None, '\'' | '"') => quote = Some(c),
                (Some(q), c) if c == q => quote = None,
                _ => {}
            }
            acc.push(c);
        }
        if quote.is_none() && !acc.is_empty() {
            out.push(std::mem::take(&mut acc));
        }
    }
    if !acc.is_empty() {
        out.push(acc);
    }
    out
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
            ';' => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
                commands.push(std::mem::take(&mut words));
            }
            c if c.is_ascii_whitespace() || c == '\u{b}' => {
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

/// The brackets are mandatory. libuci parses the index with strtol
/// and checks the end pointer, so empty brackets select index zero.
fn selector(name: &str) -> Option<(&str, i32)> {
    let (stype, subscript) = name.strip_prefix('@')?.split_once('[')?;
    let index = subscript.strip_suffix(']')?;
    let n = if index.is_empty() {
        0
    } else {
        index.trim_ascii_start().parse().ok()?
    };
    Some((stype, n))
}

/// What libuci accepts as the value in a path=value change.
fn valid_text(value: &str) -> bool {
    value
        .bytes()
        .all(|c| c >= b' ' || matches!(c, b'\t' | b'\n' | b'\r'))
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
    /// (`InvalidData`: ucode's cursor reads nothing from it then). It takes
    /// text that isn't UTF-8, so a network's name in another encoding
    /// doesn't hide the rest.
    pub fn load(&self, package: &str) -> io::Result<Option<Package>> {
        if package.is_empty() || package.contains(['/', '.']) {
            return Ok(None);
        }
        let read = |dir: &str| -> io::Result<Option<String>> {
            let bytes = self.root.read_bytes(format!("{dir}/{package}"))?;
            Ok(bytes.map(|b| String::from_utf8_lossy(&b).into_owned()))
        };
        let Some(text) = read(CONFDIR)? else {
            return Ok(None);
        };
        let mut p = Package::parse(package, &text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{CONFDIR}/{package}: {e}"),
            )
        })?;
        if let Some(delta) = read(SAVEDIR)? {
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

    #[test]
    fn an_options_values() {
        let one = |s: &str| UciValue::Single(s.to_owned());
        let list = UciValue::List(vec!["a b".to_owned(), String::new()]);
        assert_eq!(values(Some(&list)), ["a b", ""]);
        assert_eq!(values(Some(&one("a b"))), ["a b"]);
        assert_eq!(values(Some(&one(""))), Vec::<String>::new());
        assert_eq!(values(None), Vec::<String>::new());
        // an init script's config_list_foreach sees only a list
        assert_eq!(list_items(Some(&list)), ["a b", ""]);
        assert!(list_items(Some(&one("a b"))).is_empty() && list_items(None).is_empty());
        // split into words, unlike the above; blanks alone are one empty word
        assert_eq!(as_list(Some(&one(" a\t b "))), ["a", "b"]);
        assert_eq!(as_list(Some(&one("  "))), [""]);
        assert_eq!(as_list(Some(&one(""))), Vec::<String>::new());
    }

    #[test]
    fn each_kind_of_saved_change() {
        const FILE: &str = "config one 'a'\n\toption x '1'\n\toption y '2'\n\tlist l 'p'\n\tlist l 'q'\n\
            \nconfig one 'b'\n\nconfig two 'c'\n";
        let after = |delta: &str| {
            let mut p = Package::parse("t", FILE).unwrap();
            p.apply_delta(delta);
            p
        };
        let names =
            |p: &Package| -> Vec<String> { p.sections.iter().map(|s| s.name.clone()).collect() };
        let options = |p: &Package| -> Vec<(String, UciValue)> { p.sections[0].options.clone() };
        let one = |k: &str, v: &str| (k.to_owned(), UciValue::Single(v.to_owned()));
        let list = |v: &[&str]| {
            (
                "l".to_owned(),
                UciValue::List(v.iter().map(|x| (*x).to_owned()).collect()),
            )
        };
        let same = Package::parse("t", FILE).unwrap();

        // removed: an option, one of a list's values, a section either way
        assert_eq!(
            options(&after("-t.a.x\n")),
            [one("y", "2"), list(&["p", "q"])]
        );
        assert_eq!(
            options(&after("~t.a.l='p'\n")),
            [one("x", "1"), one("y", "2"), list(&["q"])]
        );
        assert_eq!(names(&after("-t.b\n")), ["a", "c"]);
        assert_eq!(names(&after("t.b=''\n")), ["a", "c"]);
        // renamed: an option in its place, and a section
        assert_eq!(
            options(&after("@t.a.x='z'\n")),
            [one("z", "1"), one("y", "2"), list(&["p", "q"])]
        );
        assert_eq!(names(&after("@t.b='d'\n")), ["a", "d", "c"]);
        // moved, no further than the end
        assert_eq!(names(&after("^t.c='0'\n")), ["c", "a", "b"]);
        assert_eq!(names(&after("^t.a='9'\n")), ["b", "c", "a"]);
        // another package's, a type's nth, and what isn't there: nothing
        for none in [
            "-u.a\n",
            "-t.@one[0]\n",
            "t.bad-name='section'\n",
            "t.a.bad-name='option'\n",
            "t.a.x.extra='value'\n",
            "t.a.x='invalid\u{7}text'\n",
            "@t.a.x='bad-name'\n",
            "@t.a='bad-name'\n",
            "t.a='two words'\n",
            "-t.a.none\n",
            "@t.none='d'\n",
            "@t.none.x='y'\n",
            "@t.a.none='y'\n",
            "^t.a='x'\n",
            "^t.none='0'\n",
            "-t.none.x\n",
            "~t.none.l='p'\n",
            "~t.a.x='1'\n",
            "|t.none.l='p'\n",
            "t.none.x='1'\n",
            "|t.a\n",
            "t\n",
            "\n",
            "'t.a.x=2\n",
        ] {
            assert_eq!(after(none), same, "{none}");
        }
    }

    #[test]
    fn a_saved_delete_can_pick_one_list_entry_by_position() {
        // uci delete t.lan.server=1 writes the index into /tmp/.uci/t.
        // It drops one entry, even where del_list would drop both copies.
        let mut p = Package::parse(
            "t",
            "config link lan\nlist server a\nlist server b\nlist server b\nlist server c\n",
        )
        .unwrap();
        p.apply_delta("-t.lan.server='1'\n-t.lan.server='12'\n-t.lan.server='-1'\n");
        assert_eq!(as_list(p.get("lan", "server")), ["a", "b", "c"]);
        // libuci reads an integer prefix with sscanf("%d").
        p.apply_delta("-t.lan.server='0'\n-t.lan.server='  +1extra'\n");
        assert_eq!(as_list(p.get("lan", "server")), ["b"]);
        // The last one gone, the list is there and empty, as in libuci.
        let mut emptied = p.clone();
        emptied.apply_delta("-t.lan.server='0'\n");
        assert_eq!(emptied.get("lan", "server"), Some(&UciValue::List(vec![])));
        p.apply_delta("-t.lan.server\n");
        assert_eq!(p.get("lan", "server"), None);
    }

    #[test]
    fn why_a_file_is_refused() {
        let why = |text: &str| Package::parse("t", text).err();
        assert_eq!(why("package t\nconfig a\n"), None);
        for (text, reason) in [
            ("package\n", "package without name"),
            ("package 'a/b'\n", "invalid character in name field"),
            ("package a b\n", "too many arguments"),
            ("config\n", "insufficient arguments"),
            ("config 'a\u{7f}'\n", "invalid character in type field"),
            ("config a b c\n", "too many arguments"),
            ("config a\noption\n", "insufficient arguments"),
            ("config a\noption b c d\n", "too many arguments"),
        ] {
            assert_eq!(why(text), Some(reason), "{text}");
        }
        // an option with no value is as if it weren't there
        let p = Package::parse("t", "config a\noption b\n").unwrap();
        assert_eq!(p.get("a", "b"), None);
    }

    /// `h * 33 + c` from 5381, its low 31 bits.
    #[test]
    fn the_hash_in_an_unnamed_sections_name() {
        assert_eq!(djbhash(None, ""), 5381);
        assert_eq!(djbhash(None, "a"), 177_670);
        assert_eq!(djbhash(None, "wifi-iface"), 52_245_881);
        assert_eq!(djbhash(None, "bridge-vlan"), 1_041_605_040);
        assert_eq!(djbhash(Some(djbhash(None, "ru")), "le"), 2_090_701_501);
    }

    #[test]
    fn a_line_that_ends_in_a_backslash() {
        assert_eq!(split_commands("a\\"), Ok(vec![vec!["a".to_owned()]]));
        assert_eq!(split_commands("\"a\\"), Err("EOF with unterminated \""));
    }

    #[test]
    fn a_file_that_cant_be_read_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path(CONFDIR)).unwrap();
        std::fs::write(root.path(format!("{CONFDIR}/bad")), "option a 'b'\n").unwrap();
        let refused = unreadable(&root, &["missing", "bad"]).unwrap();
        assert_eq!(refused.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            refused.to_string(),
            "/etc/config/bad: option/list command found before the first section"
        );
        assert!(unreadable(&root, &["missing"]).is_none());
        let mut batch = Batch::default();
        let _ = batch.set_list("a", "s", "bad name", &["x".to_owned()]);
        assert_eq!(batch, Batch::default());
    }

    #[test]
    fn text_that_isnt_utf8_hides_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for (folder, text) in [
            (
                CONFDIR,
                &b"config a 'x'\n\toption ssid 'Caf\xe9'\n\toption o '1'\n"[..],
            ),
            (SAVEDIR, &b"t.x.p='\xe9'\nt.x.q='2'\n"[..]),
        ] {
            std::fs::create_dir_all(root.path(folder)).unwrap();
            std::fs::write(root.path(format!("{folder}/t")), text).unwrap();
        }
        let p = Uci::new(root).load("t").unwrap().unwrap();
        assert_eq!(p.get_str("x", "o"), Some("1"));
        assert_eq!(p.get_str("x", "q"), Some("2"));
        assert_eq!(p.get_str("x", "ssid"), Some("Caf\u{fffd}"));
    }

    #[test]
    fn a_line_as_libuci_splits_it() {
        let options = |text: &str| -> Vec<(String, UciValue)> {
            let p = Package::parse("t", &format!("config a 'x'\n{text}")).unwrap();
            p.sections[0].options.clone()
        };
        let one = |k: &str, v: &str| (k.to_owned(), UciValue::Single(v.to_owned()));
        // several commands, empty ones too, words joined, escapes, a line that carries on
        assert_eq!(
            options("option o 1; ;option p 2\n"),
            [one("o", "1"), one("p", "2")]
        );
        assert_eq!(options("option o a'b c'\"d\"\\ e\n"), [one("o", "ab cd e")]);
        assert_eq!(options("option o 'a\nb'\n"), [one("o", "a\nb")]);
        assert_eq!(options("option o a\\\nb\n"), [one("o", "ab")]);
        // libuci ends even an unquoted word at #. Quotes and escapes
        // protect a literal # and a quote in the comment opens nothing.
        assert_eq!(
            options("option o a#b 'c\noption p 2\n"),
            [one("o", "a"), one("p", "2")]
        );
        for v in ["a\\#b", "'a#b'", "\"a#b\""] {
            assert_eq!(options(&format!("option o {v}\n")), [one("o", "a#b")]);
        }
        assert_eq!(options("option o \"a\\\nb\"\n"), [one("o", "ab")]);
        assert_eq!(options("option o 'a\\\nb'\n"), [one("o", "a\\\nb")]);
        assert_eq!(options("option o a\\\r\nb\n"), [one("o", "ab")]);
        assert_eq!(options("option o a\u{a0}b\n"), [one("o", "a\u{a0}b")]);
        assert_eq!(options("option o a\\"), [one("o", "a")]);
        for open in ["option o \"a", "option o \"a\\", "option o 'a"] {
            assert!(
                Package::parse("t", &format!("config a\n{open}\n")).is_err(),
                "{open}"
            );
        }
    }

    #[test]
    fn libucis_short_commands() {
        let p = Package::parse("t", "p t\nc link lan\no enabled 1\nl port a\nl port b\n").unwrap();
        assert_eq!(p.get_str("lan", "enabled"), Some("1"));
        assert_eq!(as_list(p.get("lan", "port")), ["a", "b"]);
    }

    #[test]
    fn sections_by_type_and_place() {
        let p = Package::parse("t", "config a 'x'\n\nconfig b 'y'\n").unwrap();
        let name = |s: &str| p.section(s).map(|s| s.name.as_str());
        assert_eq!(
            (name("@[1]"), name("@b[]"), name("@[-2]")),
            (Some("y"), Some("y"), Some("x"))
        );
        for second in ["@[+1]", "@[ 1]", "@b[0]"] {
            assert_eq!(name(second), Some("y"), "{second}");
        }
        for none in ["@b", "@", "@a[1]", "@a[-2]", "@a[x]", "@a[0", "@a[0 ]"] {
            assert_eq!(name(none), None, "{none}");
        }
        assert_eq!(UciValue::List(vec!["a".into()]).as_str(), None);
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
        let lo = p.section("loopback").unwrap().to_ucode();
        assert_eq!(
            lo,
            json!({".anonymous": false, ".type": "interface", ".name": "loopback",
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
