//! ucode's cursor: changes that are read back before they're made.

use std::io;
use std::time::Duration;

use super::{Batch, Package, Section, Uci, UciValue};
use crate::process::Runner;
use crate::root::Root;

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
        if !super::batch::valid_type(stype) || Batch::path(package, section, None).is_none() {
            return false;
        }
        let Some(p) = self.package_mut(package) else {
            return false;
        };
        if section.starts_with('@') && p.section(section).is_none() {
            return false;
        }
        p.apply_one(None, section, None, Some(stype));
        let _ = self.batch.section(package, section, stype);
        true
    }

    /// `set(package, section, option, value)` for a single value: an empty
    /// one deletes the option (nothing, where there's none).
    pub fn set(&mut self, package: &str, section: &str, option: &str, value: &str) -> bool {
        if !super::valid_text(value) || Batch::path(package, section, Some(option)).is_none() {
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
            self.batch.delete(package, section, Some(option), true)
        } else {
            self.batch.set(package, section, option, value)
        };
        true
    }

    /// `set(package, section, option, [ values ])`, as ucode does it. One
    /// value: the option deleted and made again as a list of it (so it
    /// moves to the section's end). More: the first set where the option
    /// is (an empty one deletes it), the rest added to the list. An empty
    /// list is refused. Where there was no option, an empty first value is
    /// kept, which ucode drops: a list copied is the same list.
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
        if values.iter().any(|v| !super::valid_text(v))
            || Batch::path(package, section, Some(option)).is_none()
        {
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
                let _ = self.batch.delete(package, section, Some(option), true);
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
                self.batch.delete(package, section, Some(option), true)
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
        let _ = self.batch.delete(package, section, option, true);
        true
    }

    /// The `uci batch` script the changes so far make (with `commit`s).
    pub fn script(&self) -> String {
        self.batch.script()
    }

    /// `commit()` of each of `packages` (whether changed or not), with the
    /// changes made through this cursor, through `/sbin/uci batch`. What was
    /// committed is read again when it's next asked for.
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
        let done = std::mem::take(&mut self.batch);
        // The file is what counts now: a list left empty isn't in it, and a
        // section without a name is called after its place in it.
        self.loaded
            .retain(|(name, _)| !done.packages.contains(name));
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
    use super::super::CONFDIR;
    use super::*;
    use crate::process::Cmd;
    use serde_json::json;

    /// ucode's cursor in the VM, one value each: `list-add m1 x, remove s1,
    /// list-add s1 x, remove l1, list-add l1 z, remove l2, list-add l2 p,
    /// remove s2, list-add s2 z`, all lists, in that order.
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
            c.section("uctest", "a").unwrap().to_ucode(),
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

    /// ucode's cursor in the VM, on this file and these calls, recorded
    /// `set l m, list-add l n, remove s2, list-add s2 n, set new m,
    /// list-add new n, list-add s3 k, set s1 x2` and read back the options
    /// in this order.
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
            a.to_ucode(),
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

    /// A cursor on a config `t` with this text.
    fn cursor(text: &str) -> (tempfile::TempDir, Cursor) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        root.mkdir_all(CONFDIR);
        std::fs::write(root.path("/etc/config/t"), text).unwrap();
        (dir, Cursor::new(root))
    }

    #[test]
    fn what_a_cursor_reads() {
        let (_dir, mut c) = cursor("config a 'x'\n\toption o '1'\n\nconfig a 'y'\n\nconfig b\n");
        assert_eq!(c.section_type("t", "x").as_deref(), Some("a"));
        assert_eq!(c.section_type("t", "@b[0]").as_deref(), Some("b"));
        assert_eq!(c.get("t", "x", "o"), Some(UciValue::Single("1".into())));
        let names: Vec<_> = c.of_type("t", "a").into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["x", "y"]);
        // no such config
        assert_eq!(c.section_type("none", "x"), None);
        assert_eq!(c.get("none", "x", "o"), None);
        assert_eq!(c.section("none", "x"), None);
        assert_eq!(c.of_type("none", "a"), []);
    }

    #[test]
    fn extended_lookups_apply_to_the_same_sections_before_and_after_commit() {
        let (dir, mut c) =
            cursor("config dnsmasq\noption hello 'old'\nconfig host 'pc'\nconfig dnsmasq 'dns'\n");
        let root = Root::at(dir.path());
        let text = "first line\nthen 'this'\nlast #3";
        assert!(c.set("t", "@dnsmasq[0]", "hello", text));
        assert!(c.set_list("t", "@dnsmasq[-1]", "server", &["a".into(), "b".into()]));
        assert!(c.set_list("t", "@dnsmasq[0]", "server", &["only".into()]));
        assert!(c.delete("t", "@dnsmasq[0]", Some("server")));
        assert!(c.delete("t", "@[1]", None));
        assert!(c.set_type("t", "@dnsmasq[-1]", "resolver"));
        assert!(c.set("t", "@resolver[0]", "domain", "lan"));
        assert_eq!(
            c.get("t", "dns", "domain"),
            Some(UciValue::Single("lan".into()))
        );
        assert_eq!(
            c.get("t", "@dnsmasq[0]", "hello"),
            Some(UciValue::Single(text.into()))
        );
        let output = super::super::fake::batch(&root, &c.script(), None);
        assert_eq!(output.stderr, b"");
        assert_eq!(c.package("t"), Cursor::new(root).package("t"));
    }

    #[test]
    fn an_invalid_section_type_never_reaches_the_cursor_or_the_batch() {
        let (_dir, mut c) = cursor("config device lan\n");
        assert!(!c.set_type("t", "lan", "two words"));
        assert!(!c.set_type("t", "@device[9]", "new"));
        assert_eq!(c.section_type("t", "lan").as_deref(), Some("device"));
        assert_eq!(c.script(), "");
    }

    #[test]
    fn a_cursor_never_caches_an_edit_the_batch_cannot_write() {
        let (_dir, mut c) = cursor("config wifi-device radio0\noption value 'kept'\n");
        for section in ["bad-name", "bad[0]", "bad@x", "@wifi-device"] {
            assert!(!c.set_type("t", section, "other"), "{section}");
        }
        for option in ["bad-name", "bad[0]", "@x"] {
            assert!(!c.set("t", "radio0", option, "v"), "{option}");
            assert!(!c.set_list("t", "radio0", option, &["v".into()]));
        }
        for bad in ["bad\0value", "bad\u{1f}value"] {
            assert!(!c.set("t", "radio0", "value", bad));
            assert!(!c.set_list("t", "radio0", "value", &["first".into(), bad.into()]));
        }
        assert_eq!(c.script(), "");
        assert_eq!(
            c.get("t", "radio0", "value"),
            Some(UciValue::Single("kept".into()))
        );
        assert!(c.set("t", "@wifi-device[ 0]", "value", "a\tb\nc"));
        assert_eq!(
            c.script(),
            "set t.@wifi-device[0].value='a\tb\nc'\ncommit t\n"
        );
    }

    #[test]
    fn the_fake_reports_missing_targets_and_continues_as_uci_batch_does() {
        let (dir, _) = cursor("config device lan\noption value old\n");
        let root = Root::at(dir.path());
        let output = super::super::fake::batch(
            &root,
            "set missing.lan.o=value\nset t.ghost.value=x\nadd_list t.@device[5].val=1\n\
             delete t.lan.ghost\nset t.@device[0].value=ready\ncommit t\n",
            None,
        );
        assert!(output.success());
        assert_eq!(
            output.stderr,
            b"uci: Entry not found\nuci: Invalid argument\nuci: Invalid argument\nuci: Entry not found\n"
        );
        assert_eq!(
            Cursor::new(root).get("t", "lan", "value"),
            Some(UciValue::Single("ready".into()))
        );
    }

    #[test]
    fn what_a_cursor_changes_and_refuses() {
        let (_dir, mut c) = cursor("config a 'x'\n\toption o '1'\n\tlist l 'p'\n");
        let list = |v: &[&str]| UciValue::List(v.iter().map(|s| (*s).to_owned()).collect());
        assert!(c.set_type("t", "new", "b") && c.set_type("t", "x", "c"));
        assert!(c.set_value("t", "new", "o", &UciValue::Single("2".into())));
        assert!(c.set_value("t", "new", "l", &list(&["p", "q"])));
        assert!(c.set("t", "x", "o", ""));
        // an empty first value where there was no list
        assert!(c.set_value("t", "x", "m", &list(&["", "q"])));
        assert!(c.delete("t", "x", Some("l")));
        assert_eq!(c.section_type("t", "x").as_deref(), Some("c"));
        assert_eq!(
            c.section("t", "x").unwrap().options,
            [("m".into(), list(&["", "q"]))]
        );
        let script = "set t.new=b\nset t.x=c\nset t.new.o='2'\nset t.new.l='p'\n\
                      add_list t.new.l='q'\ndelete t.x.o\nadd_list t.x.m=''\n\
                      add_list t.x.m='q'\ndelete t.x.l\ncommit t\n";
        assert_eq!(c.script(), script);
        assert!(c.delete("t", "x", None) && c.section("t", "x").is_none());

        let before = c.script();
        let one = ["v".to_owned()];
        for (package, section, option) in [
            ("t", "bad name", "o"),
            ("t", "new", "bad/option"),
            ("none", "x", "o"),
            ("t", "gone", "o"),
        ] {
            assert!(
                !c.set(package, section, option, "v"),
                "{package}.{section}.{option}"
            );
            assert!(!c.set_list(package, section, option, &one));
            assert!(!c.delete(package, section, Some(option)));
        }
        assert!(!c.set_type("t", "new", "") && !c.set_type("t", "bad name", "b"));
        assert!(!c.set_type("none", "x", "b"));
        assert_eq!(c.script(), before);
    }

    /// The cursor's changes, committed by the stand-in for `uci batch`.
    async fn committed(root: &Root, c: &mut Cursor) -> io::Result<()> {
        let said = super::super::fake::batch(root, &c.script(), None);
        let runner = crate::FakeRunner::new().answer("/sbin/uci batch", said);
        c.commit(&[], &runner).await
    }

    /// `uci del_list` of a list's last value, not committed by whoever did
    /// it: an empty list, until a commit writes a file without it.
    #[tokio::test]
    async fn an_emptied_list_is_gone_once_it_is_committed() {
        let (dir, mut c) = cursor("config a 'x'\n\tlist l 'p'\n");
        let root = Root::at(dir.path());
        root.mkdir_all(super::super::SAVEDIR);
        std::fs::write(root.path("/tmp/.uci/t"), "~t.x.l='p'\n").unwrap();
        assert_eq!(c.get("t", "x", "l"), Some(UciValue::List(Vec::new())));
        assert!(c.set("t", "x", "o", "1"));
        committed(&root, &mut c).await.unwrap();
        assert_eq!(c.get("t", "x", "l"), None);
        assert!(!c.delete("t", "x", Some("l")));
        assert!(c.set_list("t", "x", "l", &["q".to_owned()]));
        committed(&root, &mut c).await.unwrap();
        assert_eq!(c.package("t"), Cursor::new(root).package("t"));
    }

    /// A section without a name is called after its place, so the ones
    /// behind a deleted one have other names in the file written.
    #[tokio::test]
    async fn sections_are_named_anew_after_a_commit() {
        let (dir, mut c) = cursor("config a\n\noption n '1'\nconfig a\n\noption n '2'\nconfig a\n");
        let root = Root::at(dir.path());
        assert!(c.delete("t", "@a[0]", None));
        committed(&root, &mut c).await.unwrap();
        let second = c.of_type("t", "a").swap_remove(0);
        assert_eq!(second.get_str("n"), Some("2"));
        assert!(c.set("t", &second.name, "n", "changed"));
        committed(&root, &mut c).await.unwrap();
        let options: Vec<_> = Cursor::new(root)
            .of_type("t", "a")
            .iter()
            .map(|s| s.get_str("n").map(str::to_owned))
            .collect();
        assert_eq!(options, [Some("changed".to_owned()), None]);
    }

    #[tokio::test]
    async fn changes_are_made_by_uci_batch() {
        use crate::{FakeRunner, Output};
        const UCI: &str = "/sbin/uci batch";
        let (_dir, mut c) = cursor("config a 'x'\n");
        let runner = FakeRunner::new()
            .answer(UCI, Output::failed(0, "uci: Invalid argument\n"))
            .answer(UCI, Output::ok(""));
        // nothing to do: nothing is run
        c.commit(&[], &runner).await.unwrap();
        Batch::new().apply(&runner).await.unwrap();
        assert!(Batch::new().is_empty() && runner.seen().is_empty());

        assert!(c.set("t", "x", "o", "1"));
        // it says what's wrong with an exit code of 0: the changes are kept
        let e = c.commit(&["t", "bad name"], &runner).await.unwrap_err();
        assert_eq!(e.to_string(), "uci batch: uci: Invalid argument");
        c.commit(&["other"], &runner).await.unwrap();
        // each goes on to its end when whoever wanted it has gone
        let uci = || {
            let cmd = Cmd::new("/sbin/uci").timeout(Duration::from_secs(30));
            cmd.keep_on_drop()
        };
        let batch = |script: &str| uci().arg("batch").stdin(script);
        assert_eq!(
            runner.seen(),
            [
                batch("set t.x.o='1'\ncommit t\n"),
                // what it had saved by then doesn't stay
                uci().args(["revert", "t"]),
                batch("set t.x.o='1'\ncommit t\ncommit other\n")
            ]
        );
        assert_eq!(c.script(), "");
        // uci isn't there
        let mut b = Batch::new();
        assert!(b.section("t", "x", "a").apply(&runner).await.is_err());
        // others' saved changes: a commit alone is something to do
        let runner = FakeRunner::new().answer(UCI, Output::ok(""));
        Batch::new().commit("t").apply(&runner).await.unwrap();
        assert_eq!(runner.seen()[0].stdin_text(), "commit t\n");
    }
}
