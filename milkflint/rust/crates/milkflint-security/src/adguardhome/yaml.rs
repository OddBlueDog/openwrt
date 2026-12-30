//! AdGuard Home's settings file as `adguardhome.uc` reads and patches it.
//!
//! A reader for the YAML AdGuard Home writes (go-yaml's block style: maps,
//! lists, one-line scalars), enough to check the DNS chain's settings and
//! change them in place: each value keeps the lines it came from, so a
//! change rewrites only those lines and leaves everything else as AdGuard
//! Home wrote it. Scalars stay as written (raw), quotes and all; [`value`]
//! unquotes. A text of several lines (`|`, as a certificate pasted into
//! AdGuard Home's pages is kept) is passed over with its lines: its value
//! is its mark, not its text. Every rule here is the ucode's, regular expressions included
//! (musl's: `(.*?)` is greedy there, so a line's text keeps its trailing
//! spaces).

use milkflint_core::uc;
use serde_json::{Map, Value};

/// Deeper blocks than this are left unread (the ucode recursed without
/// limit; AdGuard Home's own file is five deep).
const MAX_DEPTH: usize = 200;

/// A line that isn't blank, a comment or a document marker.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    /// Its number in the file (from 0).
    n: usize,
    indent: usize,
    text: String,
}

/// What a node holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A one-line value as written.
    Scalar(String),
    /// `- item` lines.
    List(Vec<Node>),
    /// `key: value` lines, in order (a key given twice is there twice; the
    /// last one counts, at the first one's place).
    Map(Vec<(String, Node)>),
}

/// A value and the lines it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// What it holds.
    pub kind: Kind,
    /// Its first line.
    pub start: usize,
    /// The line after its last.
    pub end: usize,
    /// A map's or list's indent.
    pub indent: usize,
    /// The line of the key it's the value of.
    pub key_line: Option<usize>,
    /// That key's indent.
    pub key_indent: Option<usize>,
}

impl Node {
    const fn scalar(raw: String, n: usize) -> Self {
        Self {
            kind: Kind::Scalar(raw),
            start: n,
            end: n.saturating_add(1),
            indent: 0,
            key_line: None,
            key_indent: None,
        }
    }

    /// A map's value for `key` (its last), `None` for anything else.
    pub fn get(&self, key: &str) -> Option<&Self> {
        let Kind::Map(entries) = &self.kind else {
            return None;
        };
        entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    const fn is_map(&self) -> bool {
        matches!(self.kind, Kind::Map(_))
    }
}

/// `split(text, '\n')` without the lines `/^[ ]*(#.*)?$/` or
/// `/^(---|\.\.\.)[ ]*$/` match, each as `/^( *)(.*?)[ ]*$/` splits it.
fn lines_of(text: &str) -> Vec<Line> {
    let mut out = Vec::new();
    for (n, l) in text.split('\n').enumerate() {
        let body = l.trim_start_matches(' ');
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        let marker = l.strip_prefix("---").or_else(|| l.strip_prefix("..."));
        if marker.is_some_and(|rest| rest.bytes().all(|b| b == b' ')) {
            continue;
        }
        out.push(Line {
            n,
            indent: l.len().saturating_sub(body.len()),
            text: body.to_owned(),
        });
    }
    out
}

/// `/^([A-Za-z0-9_]+):( +(.*))?$/`: the key, and what follows its colon and
/// spaces (`None` when nothing does, not even a space).
fn key_line(text: &str) -> Option<(&str, Option<&str>)> {
    let len = text
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    let key = text.get(..len).filter(|k| !k.is_empty())?;
    let after = text.get(len..)?.strip_prefix(':')?;
    if after.is_empty() {
        return Some((key, None));
    }
    if !after.starts_with(' ') {
        return None;
    }
    Some((key, Some(after.trim_start_matches(' '))))
}

/// `/^-( |$)/`.
fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// Whether a value starts a text on the lines after it: `|` or `>`, then
/// only its indent and chomping marks (`/^[|>][0-9+-]*[ ]*(#.*)?$/`).
fn is_block_text(raw: &str) -> bool {
    raw.strip_prefix(['|', '>']).is_some_and(|rest| {
        let rest = rest
            .trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-'))
            .trim_start_matches(' ');
        rest.is_empty() || rest.starts_with('#')
    })
}

struct Parser {
    lines: Vec<Line>,
}

impl Parser {
    fn line(&self, i: usize) -> Option<&Line> {
        self.lines.get(i)
    }

    /// A one-line value, or a block text and its lines: those after `i`
    /// that are deeper than `ind`, its key's or its item's indent.
    fn scalar(&self, mut i: usize, ind: usize, raw: &str, n: usize) -> (Node, usize) {
        let mut node = Node::scalar(raw.to_owned(), n);
        if is_block_text(raw) {
            while let Some(line) = self.line(i).filter(|l| l.indent > ind) {
                node.end = line.n.saturating_add(1);
                i = i.saturating_add(1);
            }
        }
        (node, i)
    }

    /// A key's value: on its line, or the block after it (deeper, or a
    /// list at the key's own indent).
    fn value(
        &mut self,
        i: usize,
        key_ind: usize,
        raw: Option<&str>,
        n: usize,
        depth: usize,
    ) -> (Node, usize) {
        if let Some(r) = raw.filter(|r| !r.is_empty()) {
            return self.scalar(i, key_ind, r, n);
        }
        if let Some(next) = self.line(i)
            && (next.indent > key_ind || (next.indent == key_ind && is_item(&next.text)))
            && depth < MAX_DEPTH
        {
            let at = next.indent;
            return if is_item(&next.text) {
                self.list(i, at, depth.saturating_add(1))
            } else {
                self.map(i, at, depth.saturating_add(1))
            };
        }
        (Node::scalar(String::new(), n), i)
    }

    fn map(&mut self, mut i: usize, ind: usize, depth: usize) -> (Node, usize) {
        let first = self.line(i).map_or(0, |l| l.n);
        let mut node = Node {
            kind: Kind::Map(Vec::new()),
            start: first,
            end: first.saturating_add(1),
            indent: ind,
            key_line: None,
            key_indent: None,
        };
        let mut entries = Vec::new();
        while let Some(line) = self.line(i)
            && line.indent == ind
        {
            let Some((key, raw)) =
                key_line(&line.text).map(|(k, r)| (k.to_owned(), r.map(str::to_owned)))
            else {
                break;
            };
            let n = line.n;
            let (mut v, next) = self.value(i.saturating_add(1), ind, raw.as_deref(), n, depth);
            v.key_line = Some(n);
            v.key_indent = Some(ind);
            node.end = node.end.max(v.end);
            entries.push((key, v));
            i = next;
        }
        node.kind = Kind::Map(entries);
        (node, i)
    }

    fn list(&mut self, mut i: usize, ind: usize, depth: usize) -> (Node, usize) {
        let first = self.line(i).map_or(0, |l| l.n);
        let mut node = Node {
            kind: Kind::List(Vec::new()),
            start: first,
            end: first.saturating_add(1),
            indent: ind,
            key_line: None,
            key_indent: None,
        };
        let mut items = Vec::new();
        while let Some(line) = self.line(i)
            && line.indent == ind
            && is_item(&line.text)
        {
            let n = line.n;
            let rest = uc::ltrim(line.text.get(1..).unwrap_or_default()).to_owned();
            if key_line(&rest).is_some() && depth < MAX_DEPTH {
                // "- key: value": a map whose keys sit where this one's does
                let at = ind.saturating_add(line.text.len().saturating_sub(rest.len()));
                let key = Line {
                    n,
                    indent: at,
                    text: rest,
                };
                drop(self.lines.get_mut(i).map(|l| std::mem::replace(l, key)));
                let (m, next) = self.map(i, at, depth.saturating_add(1));
                node.end = node.end.max(m.end);
                items.push(m);
                i = next;
            } else {
                let (item, next) = self.scalar(i.saturating_add(1), ind, &rest, n);
                node.end = node.end.max(item.end);
                items.push(item);
                i = next;
            }
        }
        node.kind = Kind::List(items);
        (node, i)
    }
}

/// The settings' tree, `None` when the text has no lines that count.
pub fn parse(text: &str) -> Option<Node> {
    let lines = lines_of(text);
    let ind = lines.first()?.indent;
    let mut p = Parser { lines };
    Some(p.map(0, ind, 0).0)
}

/// The node at a dotted path (`dns.port`).
pub fn node_at<'a>(tree: Option<&'a Node>, path: &str) -> Option<&'a Node> {
    let mut n = tree;
    for k in path.split('.') {
        n = n?.get(k);
    }
    n
}

/// A scalar without its quotes.
pub fn unquote(raw: &str) -> String {
    let raw = uc::trim(raw);
    let inner = |q: char| {
        (raw.len() >= 2 && raw.starts_with(q) && raw.ends_with(q))
            .then(|| raw.get(1..raw.len().saturating_sub(1)).unwrap_or_default())
    };
    if let Some(s) = inner('"') {
        return s.replace("\\\"", "\"").replace("\\\\", "\\");
    }
    if let Some(s) = inner('\'') {
        return s.replace("''", "'");
    }
    raw.to_owned()
}

/// A node as plain data: strings, lists, objects (`[]`, `{}` and flow
/// lists such as `[a, b]` read as such).
pub fn node_value(n: &Node) -> Value {
    match &n.kind {
        Kind::Scalar(raw) => {
            let raw = uc::trim(raw);
            if raw == "[]" {
                return Value::Array(Vec::new());
            }
            if raw == "{}" {
                return Value::Object(Map::new());
            }
            if raw.len() >= 2
                && raw.starts_with('[')
                && raw.ends_with(']')
                && let Some(inner) = raw.get(1..raw.len().saturating_sub(1))
            {
                return Value::Array(
                    inner
                        .split(',')
                        .filter(|s| !uc::trim(s).is_empty())
                        .map(|s| Value::String(unquote(s)))
                        .collect(),
                );
            }
            Value::String(unquote(raw))
        }
        Kind::List(items) => Value::Array(items.iter().map(node_value).collect()),
        Kind::Map(entries) => {
            let last = entries.iter().map(|(k, v)| (k, n.get(k).unwrap_or(v)));
            Value::Object(last.map(|(k, v)| (k.clone(), node_value(v))).collect())
        }
    }
}

/// `value(tree, path)`: the value at a dotted path, `Null` when it isn't
/// there.
pub fn value(tree: Option<&Node>, path: &str) -> Value {
    node_at(tree, path).map_or(Value::Null, node_value)
}

/// What [`set`] puts in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Repl {
    /// `key: raw`.
    Raw(String),
    /// `key:` then `- item` lines, or `key: []`.
    List(Vec<String>),
}

fn pad(n: usize) -> String {
    " ".repeat(n)
}

/// Replaces lines `from..to` (or inserts at `from`), as `splice` does.
fn splice(lines: &mut Vec<String>, from: usize, to: usize, block: Vec<String>) {
    let from = from.min(lines.len());
    let to = to.clamp(from, lines.len());
    drop(lines.splice(from..to, block));
}

/// The settings with `path`'s value replaced (or added at the end of its
/// parent map).
///
/// `None` when the parent isn't a map in the file, or when the key wasn't
/// found and part of the file couldn't be read: it may be there, and where
/// the reading stopped is no place to add it.
pub fn set(text: &str, path: &str, repl: &Repl) -> Option<String> {
    let tree = parse(text)?;
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    let (parent, key) = match path.rsplit_once('.') {
        Some((p, k)) => (node_at(Some(&tree), p)?, k),
        None => (&tree, path),
    };
    if !parent.is_map() {
        return None;
    }
    let node = parent.get(key);
    let ind = node.and_then(|n| n.key_indent).unwrap_or(parent.indent);
    let block = match repl {
        Repl::List(items) if items.is_empty() => vec![format!("{}{key}: []", pad(ind))],
        Repl::List(items) => {
            let mut b = vec![format!("{}{key}:", pad(ind))];
            let item_pad = pad(ind.saturating_add(2));
            b.extend(items.iter().map(|r| format!("{item_pad}- {r}")));
            b
        }
        Repl::Raw(raw) => vec![format!("{}{key}: {raw}", pad(ind))],
    };
    match node {
        Some(n) => {
            let from = n.key_line.unwrap_or(n.start);
            splice(&mut lines, from, n.end.max(from.saturating_add(1)), block);
        }
        None if lines_of(text).last().is_some_and(|l| l.n >= tree.end) => return None,
        None => splice(&mut lines, parent.end, parent.end, block),
    }
    Some(lines.join("\n"))
}

/// The settings with `block` in place of the `users` key (or added at the
/// end of the file's map, or of the text when it has none).
///
/// `None` when it found no `users` but couldn't read the file to its end:
/// there may be one further on, and a second would go in before it.
pub fn replace_users(text: &str, tree: Option<&Node>, block: Vec<String>) -> Option<String> {
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    if let Some(n) = node_at(tree, "users") {
        let from = n.key_line.unwrap_or(n.start);
        splice(&mut lines, from, n.end.max(from.saturating_add(1)), block);
    } else {
        if let Some(t) = tree
            && lines_of(text).last().is_some_and(|l| l.n >= t.end)
        {
            return None;
        }
        let at = tree.map_or(lines.len(), |t| t.end);
        splice(&mut lines, at, at, block);
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use serde_json::json;

    use super::*;

    const AGH: &str = "http:\n  pprof:\n    port: 6060\n    enabled: false\n  address: 192.168.1.1:3000\n  session_ttl: 720h\nusers:\n  - name: admin\n    password: $2a$10$abc\nauth_attempts: 5\ndns:\n  bind_hosts:\n    - 0.0.0.0\n  port: 3053\n  upstream_dns:\n    - 127.0.0.1:53\n  upstream_dns_file: \"\"\n  fallback_dns: []\nschema_version: 29\n";

    #[test]
    fn reads_what_adguard_home_writes() {
        let t = parse(AGH);
        assert_eq!(value(t.as_ref(), "dns.port"), json!("3053"));
        assert_eq!(value(t.as_ref(), "dns.bind_hosts"), json!(["0.0.0.0"]));
        assert_eq!(value(t.as_ref(), "dns.fallback_dns"), json!([]));
        assert_eq!(value(t.as_ref(), "dns.upstream_dns_file"), json!(""));
        assert_eq!(
            value(t.as_ref(), "users"),
            json!([{ "name": "admin", "password": "$2a$10$abc" }])
        );
        assert_eq!(value(t.as_ref(), "http.pprof.port"), json!("6060"));
        assert_eq!(value(t.as_ref(), "nope.x"), Value::Null);
        assert_eq!(value(t.as_ref(), "dns.port.x"), Value::Null);
    }

    #[test]
    fn lines_keep_their_trailing_spaces_and_skip_comments() {
        let l = lines_of("  # c\n---  \n  a: b  \n\n...\n- x");
        assert_eq!(
            l.iter()
                .map(|x| (x.n, x.indent, x.text.as_str()))
                .collect::<Vec<_>>(),
            vec![(2, 2, "a: b  "), (5, 0, "- x")]
        );
    }

    #[test]
    fn key_lines_as_the_regexp() {
        assert_eq!(key_line("key:"), Some(("key", None)));
        assert_eq!(key_line("key:   "), Some(("key", Some(""))));
        assert_eq!(key_line("key:  v  "), Some(("key", Some("v  "))));
        assert_eq!(key_line("key:v"), None);
        assert_eq!(key_line("key:\tv"), None);
        assert_eq!(key_line(":v"), None);
        assert_eq!(key_line("a-b: v"), None);
        assert_eq!(key_line("dns:\r"), None);
    }

    #[test]
    fn unquotes_as_ucode() {
        assert_eq!(unquote(" \"a\\\"b\\\\c\" "), "a\"b\\c");
        assert_eq!(unquote("'it''s'"), "it's");
        assert_eq!(unquote("\""), "\"");
        assert_eq!(unquote("plain"), "plain");
        assert_eq!(unquote("\"\\\\\"\""), "\\\"");
    }

    #[test]
    fn flow_lists_and_empties() {
        let t = parse("a: [x, 'y' ,, \"z\"]\nb: {}\nc: [ ]\n");
        assert_eq!(value(t.as_ref(), "a"), json!(["x", "y", "z"]));
        assert_eq!(value(t.as_ref(), "b"), json!({}));
        assert_eq!(value(t.as_ref(), "c"), json!([]));
    }

    #[test]
    fn a_key_twice_keeps_its_first_place_and_last_value() {
        let t = parse("a: 1\nb: 2\na: 3\n");
        assert_eq!(value(t.as_ref(), ""), Value::Null);
        assert_eq!(
            node_value(t.as_ref().unwrap()),
            json!({ "a": "3", "b": "2" })
        );
    }

    #[test]
    fn sets_in_place_or_adds_at_the_end_of_the_parent() {
        let t = set(AGH, "dns.port", &Repl::Raw("5353".into())).unwrap();
        assert!(t.contains("\n  port: 5353\n  upstream_dns:"));
        let t = set(
            AGH,
            "dns.upstream_dns",
            &Repl::List(vec!["a".into(), "b".into()]),
        )
        .unwrap();
        assert!(t.contains("  upstream_dns:\n    - a\n    - b\n  upstream_dns_file"));
        let t = set(AGH, "dns.cache_enabled", &Repl::Raw("true".into())).unwrap();
        assert!(t.contains("  fallback_dns: []\n  cache_enabled: true\nschema_version"));
        let t = set(AGH, "dns.bind_hosts", &Repl::List(Vec::new())).unwrap();
        assert!(t.contains("  bind_hosts: []\n  port: 3053"));
        assert_eq!(set(AGH, "nope.x", &Repl::Raw("1".into())), None);
        assert_eq!(set(AGH, "dns.port.x", &Repl::Raw("1".into())), None);
        assert_eq!(set("# only\n", "a", &Repl::Raw("1".into())), None);
        let t = set("a: 1", "b", &Repl::Raw("2".into())).unwrap();
        assert_eq!(t, "a: 1\nb: 2");
    }

    /// A certificate pasted into AdGuard Home's encryption page.
    const CERT: &str = "dns:\n  port: 53\ntls:\n  enabled: true\n  certificate_chain: |\n    -----BEGIN CERTIFICATE-----\n    MIIB\n\n    -----END CERTIFICATE-----\n  private_key: |-\n    -----BEGIN PRIVATE KEY-----\n    a: b\n    -----END PRIVATE KEY-----\n  strict_sni_check: false\ndhcp:\n  enabled: true\nschema_version: 29\n";

    #[test]
    fn what_follows_a_pasted_certificate_is_read() {
        let t = parse(CERT);
        assert_eq!(value(t.as_ref(), "tls.strict_sni_check"), json!("false"));
        assert_eq!(value(t.as_ref(), "dhcp.enabled"), json!("true"));
        assert_eq!(value(t.as_ref(), "schema_version"), json!("29"));
        assert_eq!(value(t.as_ref(), "tls.private_key.a"), Value::Null);
    }

    #[test]
    fn a_change_leaves_a_pasted_certificate_whole() {
        let t = set(CERT, "schema_version", &Repl::Raw("28".into())).unwrap();
        assert_eq!(t, CERT.replace("schema_version: 29", "schema_version: 28"));
        // added at the end of its map, past the texts' lines
        let t = set(CERT, "tls.server_name", &Repl::Raw("x".into())).unwrap();
        assert!(t.contains("  strict_sni_check: false\n  server_name: x\ndhcp:"));
        // replaced: all of its lines go
        let t = set(CERT, "tls.certificate_chain", &Repl::Raw("\"\"".into())).unwrap();
        assert!(t.contains("  enabled: true\n  certificate_chain: \"\"\n  private_key: |-\n"));
    }

    #[test]
    fn block_texts_in_lists_and_their_marks() {
        let t = parse("a:\n  - |2-  # c\n    x: y\n  - z\nb: >\n  folded\nc: |x\nd: 1\n");
        assert_eq!(value(t.as_ref(), "a"), json!(["|2-  # c", "z"]));
        assert_eq!(value(t.as_ref(), "c"), json!("|x"));
        assert_eq!(value(t.as_ref(), "d"), json!("1"));
    }

    #[test]
    fn nothing_is_added_where_the_reading_stopped() {
        let odd = "a: 1\nb c: 2\n  d: 3\ne: 4\n";
        assert_eq!(set(odd, "e", &Repl::Raw("5".into())), None);
        let t = set(odd, "a", &Repl::Raw("5".into())).unwrap();
        assert_eq!(t, "a: 5\nb c: 2\n  d: 3\ne: 4\n");
    }

    #[test]
    fn list_items_that_are_maps() {
        let t = parse("users:\n- name: a\n  password: b\n-   name: c\n    password: d\n- plain\n");
        assert_eq!(
            value(t.as_ref(), "users"),
            json!([{ "name": "a", "password": "b" }, { "name": "c", "password": "d" }, "plain"])
        );
    }

    #[test]
    fn deep_nesting_stops_without_a_crash() {
        let mut text = String::new();
        for i in 0..5000 {
            text.push_str(&" ".repeat(i));
            text.push_str("k:\n");
        }
        let t = parse(&text);
        assert!(t.is_some());
    }
}
