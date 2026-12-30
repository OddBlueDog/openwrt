//! POSIX extended regular expressions as ucode's `regexp(text)` makes them.
//!
//! musl 1.2.5's `regcomp(…, REG_EXTENDED)` (`src/regex/regcomp.c`), in the
//! router's byte-based C locale, matched as `regexec` matches a C string
//! (up to its first NUL).
//!
//! banIP's option rules (`banip-options.json`) are such patterns, read at
//! run time, and the plugin checked a log term by whether `regexp()` took
//! it, so both what musl accepts and what it matches count:
//!
//! - inside a bracket a backslash is itself (`[\x01]` is `\`, `x`, `0`, `1`),
//!   a `]` first is literal, `[a-z-0]` is refused, `[[:name:]]` must be a
//!   class musl knows, `[[.` and `[[=` are refused;
//! - outside one, musl's extensions: `\xHH` and `\x{HHHH}`, `\t \n \r \f \e`,
//!   `\w \W \s \S \d \D`, `\b \B \< \>`, and any other escaped character
//!   itself;
//! - `*`, `+`, `?` or `{` with nothing before them is refused, `{m,n}` must be
//!   well formed with `m <= n <= 255`, `a**` is fine, `()` and `(|a)` are
//!   empty, a `)` with no `(` open is a literal;
//! - `^` and `$` are anchors anywhere, `.` matches a newline too.
//!
//! Matching is a Pike VM (all threads in step): linear in the subject, no
//! recursion, so a hostile value can't blow the stack.

/// Why musl refused a pattern (its `REG_*` code's name).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// `REG_BADRPT`: a repetition with nothing to repeat.
    BadRepeat,
    /// `REG_BADBR`: a bad `{…}`.
    BadBrace,
    /// `REG_EBRACE`: `\x{…` unclosed.
    Brace,
    /// `REG_EBRACK`: a `[` unclosed.
    Bracket,
    /// `REG_ERANGE`: a bad range.
    Range,
    /// `REG_ECTYPE`: an unknown class.
    Class,
    /// `REG_ECOLLATE`: collating elements.
    Collate,
    /// `REG_EESCAPE`: a trailing backslash.
    Escape,
    /// `REG_EPAREN`: a `(` unclosed.
    Paren,
    /// Too big to run (more than [`MAX_PROGRAM`] steps).
    TooBig,
}

/// The longest program a pattern may become (counted repetitions copy
/// their body). The largest banIP brings has about 560; a step can hold a
/// whole bracket.
pub const MAX_PROGRAM: usize = 20_000;
/// Maximum group/repetition nesting depth (prevents stack overflow on
/// compilation or AST drop).
const MAX_DEPTH: usize = 64;
const RE_DUP_MAX: u32 = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Alnum,
    Alpha,
    Blank,
    Cntrl,
    Digit,
    Graph,
    Lower,
    Print,
    Punct,
    Space,
    Upper,
    Xdigit,
}

impl Class {
    const fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"alnum" => Self::Alnum,
            b"alpha" => Self::Alpha,
            b"blank" => Self::Blank,
            b"cntrl" => Self::Cntrl,
            b"digit" => Self::Digit,
            b"graph" => Self::Graph,
            b"lower" => Self::Lower,
            b"print" => Self::Print,
            b"punct" => Self::Punct,
            b"space" => Self::Space,
            b"upper" => Self::Upper,
            b"xdigit" => Self::Xdigit,
            _ => return None,
        })
    }

    /// musl's `isw*` of a byte in the C locale (bytes from 0x80 are in
    /// none: they're its 0xdf80 + byte stand-ins).
    const fn has(self, c: u8) -> bool {
        match self {
            Self::Alnum => c.is_ascii_alphanumeric(),
            Self::Alpha => c.is_ascii_alphabetic(),
            Self::Blank => c == b' ' || c == b'\t',
            Self::Cntrl => c < 0x20 || c == 0x7f,
            Self::Digit => c.is_ascii_digit(),
            Self::Graph => c.is_ascii_graphic(),
            Self::Lower => c.is_ascii_lowercase(),
            Self::Print => c.is_ascii_graphic() || c == b' ',
            Self::Punct => c.is_ascii_punctuation(),
            Self::Space => matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'),
            Self::Upper => c.is_ascii_uppercase(),
            Self::Xdigit => c.is_ascii_hexdigit(),
        }
    }
}

/// A bracket expression (or a macro such as `\d`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Set {
    negate: bool,
    ranges: Vec<(u32, u32)>,
    classes: Vec<Class>,
}

impl Set {
    fn has(&self, c: u8) -> bool {
        let code = u32::from(c);
        let inside = self
            .ranges
            .iter()
            .any(|(lo, hi)| (*lo..=*hi).contains(&code))
            || self.classes.iter().any(|k| k.has(c));
        inside != self.negate
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Assert {
    Bol,
    Eol,
    WordBoundary,
    NotWordBoundary,
    WordStart,
    WordEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Empty,
    /// One character: a code (bytes as themselves; `\x{…}` may give more).
    Char(u32),
    Any,
    Set(Set),
    Assert(Assert),
    Cat(Vec<Self>),
    Alt(Vec<Self>),
    Repeat(Box<Self>, u32, Option<u32>),
}

/// The pattern's text as a C string: up to its first NUL.
fn c_bytes(s: &str) -> &[u8] {
    let b = s.as_bytes();
    b.split(|c| *c == 0).next().unwrap_or_default()
}

struct Parser<'a> {
    s: &'a [u8],
}

impl Parser<'_> {
    fn at(&self, i: usize) -> u8 {
        self.s.get(i).copied().unwrap_or(0)
    }

    /// musl's `tre_parse`, for EREs: alternatives, groups, repetitions.
    fn parse(&self) -> Result<Node, Refused> {
        // the groups open: (their alternatives so far, the branch so far)
        let mut stack: Vec<(Vec<Node>, Vec<Node>)> = Vec::new();
        let mut alts: Vec<Node> = Vec::new();
        let mut branch: Vec<Node> = Vec::new();
        let mut i = 0;
        loop {
            let c = self.at(i);
            if c == b'(' {
                if stack.len() >= MAX_DEPTH {
                    return Err(Refused::TooBig);
                }
                stack.push((std::mem::take(&mut alts), std::mem::take(&mut branch)));
                i = i.saturating_add(1);
                continue;
            }
            let mut node = if c == b')' && !stack.is_empty() {
                Node::Empty
            } else {
                let (node, next) = self.atom(i)?;
                i = next;
                node
            };
            // musl's parse_iter: repetitions, then the branch, the group
            loop {
                node = self.repeats(node, &mut i)?;
                branch.push(node);
                let after = self.at(i);
                let end = i >= self.s.len();
                if !(after == b'|' || (after == b')' && !stack.is_empty()) || end) {
                    break;
                }
                alts.push(Node::Cat(std::mem::take(&mut branch)));
                if after == b'|' {
                    i = i.saturating_add(1);
                    break;
                }
                let group = Node::Alt(std::mem::take(&mut alts));
                let Some((outer_alts, outer_branch)) = stack.pop() else {
                    return Ok(group);
                };
                if end {
                    return Err(Refused::Paren);
                }
                // ')': the group is an atom of the branch around it
                i = i.saturating_add(1);
                alts = outer_alts;
                branch = outer_branch;
                node = group;
            }
        }
    }

    /// The `*`, `+`, `?` and `{…}` after an atom.
    fn repeats(&self, mut node: Node, i: &mut usize) -> Result<Node, Refused> {
        let mut depth = 0_usize;
        loop {
            let r = self.at(*i);
            if !matches!(r, b'*' | b'+' | b'?' | b'{') {
                return Ok(node);
            }
            depth = depth.saturating_add(1);
            if depth > MAX_DEPTH {
                return Err(Refused::TooBig);
            }
            let (min, max) = if r == b'{' {
                let (min, max, next) = self.dup(i.saturating_add(1)).ok_or(Refused::BadBrace)?;
                *i = next;
                (min, max)
            } else {
                *i = i.saturating_add(1);
                match r {
                    b'+' => (1, None),
                    b'?' => (0, Some(1)),
                    _ => (0, None),
                }
            };
            node = if max == Some(0) {
                Node::Empty
            } else {
                Node::Repeat(Box::new(node), min, max)
            };
        }
    }

    /// `{m}`, `{m,}`, `{m,n}` from just after the `{`: (min, max, where
    /// the pattern goes on).
    fn dup(&self, from: usize) -> Option<(u32, Option<u32>, usize)> {
        let count = |mut i: usize| -> (Option<u32>, usize) {
            if !self.at(i).is_ascii_digit() {
                return (None, i);
            }
            let mut n: u32 = 0;
            loop {
                n = n
                    .saturating_mul(10)
                    .saturating_add(u32::from(self.at(i).saturating_sub(b'0')));
                i = i.saturating_add(1);
                if !self.at(i).is_ascii_digit() || n > RE_DUP_MAX {
                    break;
                }
            }
            (Some(n), i)
        };
        let (min, mut i) = count(from);
        let max;
        if self.at(i) == b',' {
            let (m, next) = count(i.saturating_add(1));
            max = m;
            i = next;
        } else {
            max = min;
        }
        let min = min?;
        if max.is_some_and(|m| m < min || m > RE_DUP_MAX) || min > RE_DUP_MAX {
            return None;
        }
        if self.at(i) != b'}' {
            return None;
        }
        Some((min, max, i.saturating_add(1)))
    }

    /// musl's `parse_atom`: one atom at `i`, and where the pattern goes on.
    fn atom(&self, i: usize) -> Result<(Node, usize), Refused> {
        let c = self.at(i);
        let next = i.saturating_add(1);
        Ok(match c {
            b'[' => return self.bracket(next),
            b'\\' => return self.escape(next),
            b'.' => (Node::Any, next),
            b'^' => (Node::Assert(Assert::Bol), next),
            b'$' => (Node::Assert(Assert::Eol), next),
            b'*' | b'{' | b'+' | b'?' => return Err(Refused::BadRepeat),
            b'|' => (Node::Empty, i),
            0 if i >= self.s.len() => (Node::Empty, i),
            _ => (Node::Char(u32::from(c)), next),
        })
    }

    fn macro_set(negate: bool, class: Class, extra: &[u32]) -> Node {
        Node::Set(Set {
            negate,
            ranges: extra.iter().map(|c| (*c, *c)).collect(),
            classes: vec![class],
        })
    }

    /// After a backslash.
    fn escape(&self, at: usize) -> Result<(Node, usize), Refused> {
        let ch = self.at(at);
        let next = at.saturating_add(1);
        let under = u32::from(b'_');
        Ok(match ch {
            0 if at >= self.s.len() => return Err(Refused::Escape),
            b't' => (Node::Char(9), next),
            b'n' => (Node::Char(10), next),
            b'r' => (Node::Char(13), next),
            b'f' => (Node::Char(12), next),
            b'e' => (Node::Char(27), next),
            b'w' => (Self::macro_set(false, Class::Alnum, &[under]), next),
            b'W' => (Self::macro_set(true, Class::Alnum, &[under]), next),
            b's' => (Self::macro_set(false, Class::Space, &[]), next),
            b'S' => (Self::macro_set(true, Class::Space, &[]), next),
            b'd' => (Self::macro_set(false, Class::Digit, &[]), next),
            b'D' => (Self::macro_set(true, Class::Digit, &[]), next),
            b'b' => (Node::Assert(Assert::WordBoundary), next),
            b'B' => (Node::Assert(Assert::NotWordBoundary), next),
            b'<' => (Node::Assert(Assert::WordStart), next),
            b'>' => (Node::Assert(Assert::WordEnd), next),
            b'x' => {
                let mut pos = next;
                let braced = self.at(pos) == b'{';
                let len = if braced { 8 } else { 2 };
                if braced {
                    pos = pos.saturating_add(1);
                }
                let mut value: u32 = 0;
                let mut digits = 0_usize;
                while digits < len && value < 0x11_0000 {
                    let Some(digit) = char::from(self.at(pos)).to_digit(16) else {
                        break;
                    };
                    value = value.saturating_mul(16).saturating_add(digit);
                    pos = pos.saturating_add(1);
                    digits = digits.saturating_add(1);
                }
                if braced {
                    if self.at(pos) != b'}' {
                        return Err(Refused::Brace);
                    }
                    pos = pos.saturating_add(1);
                }
                (Node::Char(value), pos)
            }
            // anything else escaped is itself (`\{`, `\|`, `\1`, `\.` …)
            _ => (Node::Char(u32::from(ch)), next),
        })
    }

    /// A bracket expression from just after its `[`.
    fn bracket(&self, from: usize) -> Result<(Node, usize), Refused> {
        let mut i = from;
        let negate = self.at(i) == b'^';
        if negate {
            i = i.saturating_add(1);
        }
        let start = i;
        let mut set = Set {
            negate,
            ranges: Vec::new(),
            classes: Vec::new(),
        };
        loop {
            if i >= self.s.len() {
                return Err(Refused::Bracket);
            }
            let c = self.at(i);
            if c == b']' && i != start {
                return Ok((Node::Set(set), i.saturating_add(1)));
            }
            let c1 = self.at(i.saturating_add(1));
            let c2 = self.at(i.saturating_add(2));
            if c == b'-' && i != start && c1 != b']' && (c1 != b'-' || c2 == b']') {
                return Err(Refused::Range);
            }
            if c == b'[' && (c1 == b'.' || c1 == b'=') {
                return Err(Refused::Collate);
            }
            if c == b'[' && c1 == b':' {
                let name_at = i.saturating_add(2);
                let rest = self.s.get(name_at..).unwrap_or_default();
                // CHARCLASS_NAME_MAX is 14
                let colon = rest.iter().take(14).position(|b| *b == b':');
                let class = colon.and_then(|len| rest.get(..len)).and_then(Class::named);
                let close = colon.map(|len| name_at.saturating_add(len).saturating_add(1));
                match (class, close) {
                    (Some(k), Some(close)) if self.at(close) == b']' => {
                        set.classes.push(k);
                        i = close.saturating_add(1);
                        continue;
                    }
                    _ => return Err(Refused::Class),
                }
            }
            let lo = u32::from(c);
            let mut hi = lo;
            i = i.saturating_add(1);
            if c1 == b'-' && c2 != b']' {
                hi = u32::from(c2);
                // a pattern that ends here has 0 at `c2`
                if lo > hi {
                    return Err(Refused::Range);
                }
                i = i.saturating_add(2);
            }
            set.ranges.push((lo, hi));
        }
    }
}

/// One step of the program.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Inst {
    Char(u32),
    Any,
    Set(Set),
    Assert(Assert),
    Split(usize, usize),
    Jmp(usize),
    Match,
}

struct Compiler {
    prog: Vec<Inst>,
}

impl Compiler {
    fn emit(&mut self, i: Inst) -> Result<usize, Refused> {
        if self.prog.len() >= MAX_PROGRAM {
            return Err(Refused::TooBig);
        }
        self.prog.push(i);
        Ok(self.prog.len().saturating_sub(1))
    }

    fn patch(&mut self, at: usize, inst: Inst) {
        if let Some(slot) = self.prog.get_mut(at) {
            *slot = inst;
        }
    }

    fn node(&mut self, n: &Node) -> Result<(), Refused> {
        match n {
            Node::Empty => {}
            Node::Char(c) => {
                let _: usize = self.emit(Inst::Char(*c))?;
            }
            Node::Any => {
                let _: usize = self.emit(Inst::Any)?;
            }
            Node::Set(s) => {
                let _: usize = self.emit(Inst::Set(s.clone()))?;
            }
            Node::Assert(a) => {
                let _: usize = self.emit(Inst::Assert(*a))?;
            }
            Node::Cat(items) => {
                for x in items {
                    self.node(x)?;
                }
            }
            Node::Alt(items) => {
                let mut jumps = Vec::new();
                let last = items.len().saturating_sub(1);
                for (k, x) in items.iter().enumerate() {
                    if k == last {
                        self.node(x)?;
                    } else {
                        let split = self.emit(Inst::Split(0, 0))?;
                        self.node(x)?;
                        jumps.push(self.emit(Inst::Jmp(0))?);
                        let after = self.prog.len();
                        self.patch(split, Inst::Split(split.saturating_add(1), after));
                    }
                }
                let end = self.prog.len();
                for j in jumps {
                    self.patch(j, Inst::Jmp(end));
                }
            }
            Node::Repeat(body, min, max) => {
                for _ in 0..*min {
                    let before = self.prog.len();
                    self.node(body)?;
                    // a body without a step stays one however often
                    if self.prog.len() == before {
                        break;
                    }
                }
                match max {
                    None => {
                        let split = self.emit(Inst::Split(0, 0))?;
                        self.node(body)?;
                        let _: usize = self.emit(Inst::Jmp(split))?;
                        let after = self.prog.len();
                        self.patch(split, Inst::Split(split.saturating_add(1), after));
                    }
                    Some(max) => {
                        let mut splits = Vec::new();
                        for _ in *min..*max {
                            splits.push(self.emit(Inst::Split(0, 0))?);
                            self.node(body)?;
                        }
                        let end = self.prog.len();
                        for s in splits {
                            self.patch(s, Inst::Split(s.saturating_add(1), end));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// A compiled pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Regex {
    prog: Vec<Inst>,
}

/// Whether musl's `regcomp` takes `pattern` (ucode's `regexp()` doesn't
/// throw). Only the syntax is checked: nothing is built.
pub fn valid(pattern: &str) -> bool {
    Parser {
        s: c_bytes(pattern),
    }
    .parse()
    .is_ok()
}

const fn word(c: Option<u8>) -> bool {
    match c {
        Some(c) => c.is_ascii_alphanumeric() || c == b'_',
        None => false,
    }
}

impl Regex {
    /// `regexp(pattern)`.
    ///
    /// # Errors
    /// What musl refuses, or a program past [`MAX_PROGRAM`] steps.
    pub fn new(pattern: &str) -> Result<Self, Refused> {
        let node = Parser {
            s: c_bytes(pattern),
        }
        .parse()?;
        let mut c = Compiler { prog: Vec::new() };
        c.node(&node)?;
        let _: usize = c.emit(Inst::Match)?;
        Ok(Self { prog: c.prog })
    }

    fn assert_holds(a: Assert, s: &[u8], pos: usize) -> bool {
        let before = pos.checked_sub(1).and_then(|p| s.get(p).copied());
        let after = s.get(pos).copied();
        match a {
            Assert::Bol => pos == 0,
            Assert::Eol => pos >= s.len(),
            Assert::WordBoundary => word(before) != word(after),
            Assert::NotWordBoundary => word(before) == word(after),
            Assert::WordStart => !word(before) && word(after),
            Assert::WordEnd => word(before) && !word(after),
        }
    }

    /// Adds `start` and what it leads to without reading (splits, jumps,
    /// assertions that hold) to `list`; `true` when that reaches the end.
    /// `seen` has the last position (from 1) each step was added at.
    fn add(
        &self,
        list: &mut Vec<usize>,
        seen: &mut [usize],
        start: usize,
        s: &[u8],
        pos: usize,
    ) -> bool {
        let round = pos.saturating_add(1);
        let mut work = vec![start];
        let mut matched = false;
        while let Some(pc) = work.pop() {
            match seen.get_mut(pc) {
                Some(mark) if *mark != round => *mark = round,
                _ => continue,
            }
            match self.prog.get(pc) {
                Some(Inst::Split(a, b)) => {
                    work.push(*b);
                    work.push(*a);
                }
                Some(Inst::Jmp(a)) => work.push(*a),
                Some(Inst::Assert(a)) => {
                    if Self::assert_holds(*a, s, pos) {
                        work.push(pc.saturating_add(1));
                    }
                }
                Some(Inst::Match) => matched = true,
                _ => list.push(pc),
            }
        }
        matched
    }

    /// `match(subject, re) != null`: found anywhere in the subject (up to
    /// its first NUL).
    pub fn is_match(&self, subject: &str) -> bool {
        let s = c_bytes(subject);
        let mut seen = vec![0; self.prog.len()];
        let mut now: Vec<usize> = Vec::new();
        let mut next: Vec<usize> = Vec::new();
        for pos in 0..=s.len() {
            // a new start at every position (an unanchored search)
            if self.add(&mut now, &mut seen, 0, s, pos) {
                return true;
            }
            let Some(&c) = s.get(pos) else {
                return false;
            };
            for &pc in &now {
                let step = match self.prog.get(pc) {
                    Some(Inst::Char(x)) => *x == u32::from(c),
                    Some(Inst::Set(set)) => set.has(c),
                    // any character: the list has no other steps
                    _ => true,
                };
                if step
                    && self.add(
                        &mut next,
                        &mut seen,
                        pc.saturating_add(1),
                        s,
                        pos.saturating_add(1),
                    )
                {
                    return true;
                }
            }
            std::mem::swap(&mut now, &mut next);
            next.clear();
        }
        false
    }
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

    fn m(p: &str, s: &str) -> bool {
        Regex::new(p).unwrap().is_match(s)
    }

    #[test]
    fn backslashes_in_brackets_are_themselves() {
        // as the VM's ucode matched banIP's log-term rule
        let p = r"^[^\x01-\x1f\x7f]{1,200}$";
        for (s, want) in [
            ("abc", true),
            ("ABC", false),
            ("x", false),
            ("1", false),
            ("a\u{1}b", true),
            ("a\\b", false),
            ("f", false),
            ("7", false),
            ("0", false),
            ("ok term", true),
            ("a\u{7f}b", true),
            ("é", true),
        ] {
            assert_eq!(m(p, s), want, "{s:?}");
        }
    }

    #[test]
    fn the_option_rules() {
        let feed = "^[a-z0-9]{3,15}$|^allowlist$|^blocklist$";
        assert!(m(feed, "debl") && m(feed, "allowlist") && !m(feed, "ab") && !m(feed, "Debl"));
        let flag = "^(tcp|udp|[0-9]{1,5}(-[0-9]{1,5})?)( (tcp|udp|[0-9]{1,5}(-[0-9]{1,5})?))*$";
        assert!(m(flag, "udp 51820") && m(flag, "tcp 80-90 443") && !m(flag, "udp  1"));
        assert!(!m(flag, "123456") && !m(flag, ""));
        let expiry = "^([1-9][0-9]{0,6}(ms|s|m|h|d)){1,4}$";
        assert!(
            m(expiry, "1h30m") && m(expiry, "5ms") && !m(expiry, "0s") && !m(expiry, "1s1s1s1s1s")
        );
        let url =
            "^https?://[A-Za-z0-9-]+\\.[A-Za-z0-9.-]+(:[0-9]{1,5})?(/[A-Za-z0-9._?&+=:~#%/-]*)?$";
        assert!(m(url, "https://a.b/c?d=1") && !m(url, "https://a.b/c d") && !m(url, "ftp://a.b"));
        let mail = "^[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9.-]{1,190}\\.[A-Za-z]{2,24}$";
        assert!(m(mail, "me@example.com") && !m(mail, "me@localhost"));
        assert!(m("^[ -~]{1,100}$", "banIP notification") && !m("^[ -~]{1,100}$", "tab\there"));
        // a hostile value: long, no stack used
        let long = format!("udp {}", "1 ".repeat(500_000));
        assert!(!m(flag, &long));
        assert!(m(flag, long.trim_end()));
    }

    #[test]
    fn what_musl_refuses() {
        for bad in [
            "*a",
            "a|*b",
            "(*a)",
            "{1}",
            "a{",
            "a{,3}",
            "a{2,1}",
            "a{256}",
            "a{1,2,3}",
            "[a",
            "[a-z-0]",
            "[[:foo:]]",
            "[[.a.]]",
            "[[=a=]]",
            "[z-a]",
            "a\\",
            "(a",
            "((a)",
            "\\x{41",
            "[[:alpha:]",
            "[a-",
            "[a-z",
            "[-",
        ] {
            assert!(!valid(bad), "{bad}");
            assert!(Regex::new(bad).is_err(), "{bad}");
        }
        for ok in [
            "a**",
            "^*",
            "()",
            "(|a)",
            "(a|)",
            "a)",
            "a{1,}",
            "a{0}",
            "[]a]",
            "[^]a]",
            "[a-]",
            "[-a]",
            "[a-z--@]",
            "\\d+",
            "\\x41",
            "\\x{41}",
            "\\{",
            "a{255}",
            "[[:alpha:]_]",
            "[\\]",
            "$a^",
            "a|",
            "|",
            "",
        ] {
            assert!(valid(ok), "{ok}");
            assert!(Regex::new(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn matching() {
        assert!(m("a)", "xa)y"));
        assert!(m("^$", ""));
        assert!(!m("^$", "a"));
        assert!(m("a.c", "a\nc"));
        assert!(m("\\x41", "A"));
        assert!(m("\\d\\s\\w", "1 _"));
        assert!(m("\\bcat\\b", "a cat."));
        assert!(!m("\\bcat\\b", "concat"));
        assert!(m("^(a|b)*c$", "ababc"));
        assert!(m("^a{0}b$", "b"));
        assert!(m("^(a*)*$", "aaaa"));
        assert!(m("x", "ax\0"));
        assert!(!m("y", "a\0y"), "a C string ends at its NUL");
        assert!(m("^account[ \t]+ban_notify([ \t]|$)", "account ban_notify"));
        assert!(!m(
            "^account[ \t]+ban_notify([ \t]|$)",
            "account ban_notifyx"
        ));
        assert!(m("[[:upper:]][[:digit:]]", "xA1"));
        assert!(!m("[^[:alpha:]]", "abc"));
        assert!(m("(a|b)c|d", "bc"));
        assert!(m("((a)(b))+", "abab"));
    }

    /// Each class against what C's `isalnum()` and the rest take, a byte
    /// at a time (NUL ends a subject, and past 0x7f is in none).
    #[test]
    fn the_classes() {
        let count = |pattern: &str| {
            let re = Regex::new(pattern).unwrap();
            (1..=0x7f_u8)
                .filter(|c| re.is_match(&char::from(*c).to_string()))
                .count()
        };
        for (class, n) in [
            ("alnum", 62),
            ("alpha", 52),
            ("blank", 2),
            ("cntrl", 32),
            ("digit", 10),
            ("graph", 94),
            ("lower", 26),
            ("print", 95),
            ("punct", 32),
            ("space", 6),
            ("upper", 26),
            ("xdigit", 22),
        ] {
            assert_eq!(count(&format!("[[:{class}:]]")), n, "{class}");
            assert_eq!(count(&format!("[^[:{class}:]]")), 127 - n, "not {class}");
        }
        for (escape, n) in [
            ("w", 63),
            ("W", 64),
            ("s", 6),
            ("S", 121),
            ("d", 10),
            ("D", 117),
        ] {
            assert_eq!(count(&format!("\\{escape}")), n, "{escape}");
        }
        for (escape, c) in [
            ("t", "\t"),
            ("n", "\n"),
            ("r", "\r"),
            ("f", "\x0c"),
            ("e", "\x1b"),
        ] {
            assert!(m(&format!("^\\{escape}$"), c), "{escape}");
        }
    }

    #[test]
    fn words_edges() {
        assert!(m("\\<cat\\>", "a cat.") && !m("\\<cat\\>", "cats"));
        assert!(m("o\\Bn", "con") && !m("n\\B", "con") && m("\\B", "") && !m("\\B", "a"));
    }

    /// A pattern that would take too much memory or time is refused.
    #[test]
    fn patterns_past_the_limits() {
        for big in [
            "(".repeat(MAX_DEPTH + 1),
            format!("a{}", "*".repeat(MAX_DEPTH + 1)),
            "(a{255}){100}".to_owned(),
            "((a{255}){255}){255}".to_owned(),
        ] {
            assert_eq!(Regex::new(&big).unwrap_err(), Refused::TooBig);
        }
        assert!(Regex::new("(a{255}){70}").is_ok());
    }

    /// Repeats of nothing, one within the other: each is one step of work,
    /// not as many as their counts multiplied.
    #[test]
    fn a_repeat_of_nothing_is_compiled_once() {
        let nested = |inner: &str, count: &str, deep: usize| {
            format!(
                "{}{inner}{}a",
                "(".repeat(deep),
                format!("){count}").repeat(deep)
            )
        };
        let patterns = [
            nested("", "{255}", 25),
            nested("b{0}", "{255}", 25),
            nested("()()", "{200}{255}", 15),
        ];
        let (done, ready) = std::sync::mpsc::channel();
        let _: std::thread::JoinHandle<()> = std::thread::spawn(move || {
            for p in patterns {
                let found = Regex::new(&p).map(|re| (re.is_match(""), re.is_match("ba")));
                done.send((p, found)).unwrap();
            }
        });
        for _ in 0..3 {
            let (p, found) = ready
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("compiled at once");
            assert_eq!(found, Ok((false, true)), "{p}");
        }
    }

    proptest! {
        #[test]
        fn never_panics(p in ".{0,40}", s in ".{0,80}") {
            if let Ok(r) = Regex::new(&p) {
                let _ = r.is_match(&s);
            }
            let _ = valid(&p);
        }

        #[test]
        fn literal_text_finds_itself(s in "[a-z0-9 ]{1,30}") {
            let subject = format!("x{s}y");
            prop_assert!(m(&s, &subject));
        }
    }
}
