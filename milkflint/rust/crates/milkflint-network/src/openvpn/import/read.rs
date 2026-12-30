//! A config read as OpenVPN's own parser reads it.

use zeroize::Zeroizing;

use super::Refused;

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

/// Whether a line starts with one of [`INIT_READS`] as OpenWrt's init
/// matches it (`^[ \t]*<option>[ \t]+`).
pub(super) fn init_would_read(line: &str) -> bool {
    let l = line.trim_start_matches([' ', '\t']);
    INIT_READS.iter().any(|o| {
        l.strip_prefix(o)
            .is_some_and(|rest| rest.starts_with([' ', '\t']))
    })
}

/// `isspace` in the C locale, and the line's end.
pub(super) const fn is_space(c: char) -> bool {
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
pub(super) fn trim_blank(line: &str) -> &str {
    line.trim_start_matches(|c: char| is_space(c) && c != '\0')
}

/// One option or inline file of a config.
#[derive(Debug)]
pub(super) enum Item {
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
pub(super) fn parse(text: &str, first: usize) -> Result<Vec<Item>, Refused> {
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
