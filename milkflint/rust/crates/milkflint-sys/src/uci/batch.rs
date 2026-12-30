//! Changes to configs, made by `/sbin/uci batch`.

use std::fmt::Write as _;
use std::io;
use std::time::Duration;

use crate::process::{Cmd, Runner};

/// Changes for libuci to make: lines for `uci batch`, each value quoted as
/// libuci reads it back, then `commit` of the packages touched.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Batch {
    lines: Vec<String>,
    pub(super) packages: Vec<String>,
}

/// `'value'`, with `'` written as `'\''`.
pub(super) fn quote(value: &str) -> String {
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

/// Characters a section type can contain in an unquoted batch command.
pub(super) fn valid_type(s: &str) -> bool {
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

    pub(super) fn path(package: &str, section: &str, option: Option<&str>) -> Option<String> {
        if !super::valid_str(package, true, true)
            || option.is_some_and(|o| !super::valid_str(o, true, false))
        {
            return None;
        }
        let mut path = if super::valid_str(section, true, false) {
            format!("{package}.{section}")
        } else {
            let (stype, index) = super::selector(section)?;
            if !stype.is_empty() && !valid_type(stype) {
                return None;
            }
            // Normalize whitespace and signs before writing unquoted.
            format!("{package}.@{stype}[{index}]")
        };
        if let Some(opt) = option {
            path.push('.');
            path.push_str(opt);
        }
        Some(path)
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
            .filter(|_| valid_type(stype))
            .map(|p| format!("set {p}={stype}"));
        self.push(package, line)
    }

    /// A list option set whole (deleted where it's there, then each value
    /// added).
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
        // `delete` is an error for one that isn't there; this is not
        let _ = self.push(package, Some(format!("set {p}=''")));
        for v in values {
            let line = format!("add_list {p}={}", quote(v));
            self.lines.push(line);
        }
        self
    }

    /// A list option set as ucode's cursor `set(…, [values])` sets it
    /// (checked in the VM): two values or more in the option's place
    /// (`set` of the first, `add_list` of the rest), one value as a list at
    /// the section's end (`delete` of the option when it's `present`, then
    /// `add_list`). No values: deleted. An empty first value before others
    /// is left out, as there.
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
            [] => self.delete(package, section, Some(option), present),
            [only] if !present => self.push(package, Some(format!("add_list {p}={}", quote(only)))),
            [only] => self
                .delete(package, section, Some(option), true)
                .add_list(package, section, option, only),
            [first, rest @ ..] => {
                let _ = self.push(package, Some(format!("set {p}={}", quote(first))));
                for v in rest {
                    self.lines.push(format!("add_list {p}={}", quote(v)));
                }
                self
            }
        }
    }

    /// `delete package.section[.option]`, if it's `present`: for one that
    /// isn't, `uci` reports an error, and the whole save counts as failed.
    pub fn delete(
        &mut self,
        package: &str,
        section: &str,
        option: Option<&str>,
        present: bool,
    ) -> &mut Self {
        let line = Self::path(package, section, option)
            .filter(|_| present)
            .map(|p| format!("delete {p}"));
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
        if super::valid_str(package, true, true) {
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

    pub(super) async fn apply_with_timeout(
        &self,
        runner: &impl Runner,
        timeout: Duration,
    ) -> io::Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        // The command following a bad value still runs, even a commit
        // after a partially written list. Refuse before sending any of it.
        if self.lines.iter().any(|line| !super::valid_text(line)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid UCI value",
            ));
        }
        // cut short, it would leave the changes it had saved without their
        // commit: the package's next commit would make that half
        let uci = || Cmd::new("/sbin/uci").timeout(timeout).keep_on_drop();
        let ran = runner.run(uci().arg("batch").stdin(self.script())).await;
        let done = ran.and_then(|out| {
            if out.success() && out.stderr.is_empty() {
                return Ok(());
            }
            let why = out.stderr_text();
            Err(io::Error::other(format!("uci batch: {}", why.trim())))
        });
        if done.is_err() {
            // `uci` saves each change in SAVEDIR before the commit: left
            // there, it counts for every reader, and the next commit of the
            // package makes it
            for package in &self.packages {
                drop(runner.run(uci().arg("revert").arg(package)).await);
            }
        }
        done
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

    #[test]
    fn package_names_allow_hyphens_but_section_and_option_names_do_not() {
        let mut b = Batch::new();
        let _ = b
            .set("my-pkg", "sec", "opt", "kept")
            .set("my-pkg", "@wifi-device[-1]", "opt", "radio")
            .set("my-pkg", "bad-section", "opt", "ignored")
            .set("my-pkg", "sec", "bad-opt", "ignored")
            .set("my-pkg", "@device", "opt", "ignored")
            .commit("bad[0]");
        assert_eq!(
            b.script(),
            "set my-pkg.sec.opt='kept'\nset my-pkg.@wifi-device[-1].opt='radio'\ncommit my-pkg\n"
        );
    }

    #[tokio::test]
    async fn batch_and_saved_changes_agree_on_control_characters() {
        for byte in (0_u8..=32).chain([127]) {
            let text = format!("it's a\nvalue{}end\\", char::from(byte));
            let accepted = matches!(byte, 9 | 10 | 13 | 32 | 127);
            let mut batch = Batch::new();
            let _ = batch.set("t", "s", "o", &text);
            let runner = crate::FakeRunner::new().answer("/sbin/uci batch", crate::Output::ok(""));
            let result = batch.apply(&runner).await;
            assert_eq!(result.is_ok(), accepted, "byte {byte}");
            assert_eq!(runner.seen().len(), usize::from(accepted));

            let mut package =
                crate::uci::Package::parse("t", "config x s\noption o before\n").unwrap();
            let script = batch.script();
            let delta = script
                .strip_prefix("set ")
                .unwrap()
                .strip_suffix("commit t\n")
                .unwrap();
            package.apply_delta(delta);
            let expected = if accepted { text.as_str() } else { "before" };
            assert_eq!(package.get_str("s", "o"), Some(expected), "byte {byte}");
        }
    }

    #[tokio::test]
    async fn a_bad_list_value_cannot_delete_the_previous_list_before_refusal() {
        let runner = crate::FakeRunner::default();
        let mut b = Batch::new();
        let _ = b.set_list("t", "lan", "dns", &["ok".into(), "bad\0value".into()]);
        assert!(b.apply(&runner).await.is_err());
        assert_eq!(runner.seen(), Vec::<Cmd>::new());
    }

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

    /// What the option `o` of section `t.s` is once the changes are made.
    fn made(config: &str, change: impl Fn(&mut Batch)) -> Result<Vec<String>, String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let root = crate::Root::at(dir.path());
        root.mkdir_all(crate::uci::CONFDIR);
        std::fs::write(root.path("/etc/config/t"), config).map_err(|e| e.to_string())?;
        let mut batch = Batch::new();
        change(&mut batch);
        let output = crate::uci::fake::batch(&root, &batch.script(), None);
        if !output.stderr.is_empty() {
            return Err(output.stderr_text());
        }
        let package = crate::uci::load(&root, "t").ok_or("no config")?;
        Ok(crate::uci::values(package.get("s", "o")))
    }

    #[test]
    fn a_list_is_set_whether_or_not_the_option_is_there() {
        let list = |values: &[&str]| values.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();
        for there in ["", "option o x\n", "list o x\nlist o y\n"] {
            let config = format!("config t s\n{there}");
            for values in [&[][..], &["a"], &["a", "b"], &["", "b"]] {
                let values = list(values);
                let set = made(&config, |b| {
                    let _ = b.set_list("t", "s", "o", &values);
                });
                assert_eq!(set.as_ref(), Ok(&values), "{there}");
                // an empty first value goes, as with ucode's cursor
                let ucode = made(&config, |b| {
                    let _ = b.set_list_as_ucode("t", "s", "o", &values, !there.is_empty());
                });
                let kept = values.strip_prefix(&[String::new()]).unwrap_or(&values);
                assert_eq!(ucode.as_deref(), Ok(kept), "{there}");
            }
        }
        let nowhere = made("config t other\n", |b| {
            let _ = b.set_list("t", "s", "o", &list(&["a"]));
        });
        assert!(nowhere.is_err(), "{nowhere:?}");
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
            .delete("milkflint", "old", None, true)
            .delete("network", "gone", None, false)
            .set("bad.pkg", "x", "y", "ignored")
            .set("milkflint", "x y", "z", "ignored");
        assert_eq!(
            b.script(),
            "set milkflint.logs.note='it'\\''s; rm -rf /'\nset dhcp.@dnsmasq[0].server=''\n\
             add_list dhcp.@dnsmasq[0].server='1.1.1.1'\nadd_list dhcp.@dnsmasq[0].server='9.9.9.9'\n\
             delete milkflint.old\ncommit milkflint\ncommit dhcp\n"
        );
    }
}
