//! What the package updater (`milkflint-system`'s `pkg_update`) asks a
//! feature's hook (`/usr/libexec/milkflint/pkg-update.d/<feature>`).

use std::cmp::Reverse;
use std::ffi::OsString;

use milkflint_sys::Root;

/// How many versions' settings a feature keeps, the ones just saved included.
const KEEP: usize = 2;

/// One call of a hook: `<before|settings_ok|after> <ver> [from] [back]
/// [rollback]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asked {
    /// `before`, `settings_ok` or `after`.
    pub func: String,
    /// The version going on.
    pub ver: String,
    /// The version it replaces, if known.
    pub from: Option<String>,
    /// That one is newer.
    pub back: bool,
    /// The old version going back on after a failed update.
    pub rollback: bool,
}

impl Asked {
    /// The hook's arguments read; `None` without a function and a version.
    pub fn new(args: &[OsString]) -> Option<Self> {
        let arg = |i: usize| {
            args.get(i)
                .map_or_else(String::new, |a| a.to_string_lossy().into_owned())
        };
        let yes = |i: usize| matches!(arg(i).as_str(), "true" | "1");
        let asked = Self {
            func: arg(0),
            ver: arg(1),
            from: Some(arg(2)).filter(|v| !v.is_empty() && v != "-"),
            back: yes(3),
            rollback: yes(4),
        };
        (!asked.func.is_empty() && !asked.ver.is_empty()).then_some(asked)
    }
}

/// Where `ver`'s settings are kept in `dir`; `None` for a version that
/// would lead out of it.
pub fn kept_in(dir: &str, ver: Option<&str>) -> Option<String> {
    ver.filter(|v| !v.is_empty() && !v.contains(['/', '\0']) && !v.contains(".."))
        .map(|ver| format!("{dir}/{ver}"))
}

/// The settings in `dir` to drop: all but the newest of those not in `spare`
/// (the version that's on, the one going on).
pub fn outdated(root: &Root, dir: &str, spare: &[&str]) -> Vec<String> {
    let mut found = root.list(dir);
    found.retain(|name| !spare.contains(&name.as_str()));
    let changed = |name: &String| {
        let path = root.path(format!("{dir}/{name}"));
        std::fs::metadata(path).and_then(|m| m.modified()).ok()
    };
    found.sort_by_cached_key(|name| Reverse(changed(name)));
    found.split_off(found.len().min(KEEP.saturating_sub(1)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;

    #[test]
    fn kept_settings_stay_in_their_folder() {
        let at = |ver| kept_in("/kept", ver);
        assert_eq!(
            at(Some("1.9.1-r1000")).as_deref(),
            Some("/kept/1.9.1-r1000")
        );
        for bad in [None, Some(""), Some("../evil"), Some("a/b"), Some("x\0y")] {
            assert_eq!(at(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_the_newest_older_settings_stay() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        assert_eq!(outdated(&root, "/kept", &[]), Vec::<String>::new());
        root.mkdir("/kept", 0o755);
        for (name, age) in [
            ("1.0", 40),
            ("1.1", 30),
            ("1.2", 10),
            ("1.3", 20),
            ("2.0", 0),
        ] {
            let file = std::fs::File::create(root.path(format!("/kept/{name}"))).unwrap();
            let at = SystemTime::now()
                .checked_sub(Duration::from_secs(age))
                .unwrap();
            file.set_modified(at).unwrap();
        }
        assert_eq!(outdated(&root, "/kept", &["1.0", "2.0"]), ["1.3", "1.1"]);
        assert_eq!(
            outdated(&root, "/kept", &["1.0", "1.1", "1.3", "2.0"]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_hooks_arguments() {
        let asked = |words: &[&str]| {
            let args: Vec<OsString> = words.iter().map(OsString::from).collect();
            Asked::new(&args)
        };
        for nothing in [&[][..], &["before"], &["", "1.0"], &["before", ""]] {
            assert_eq!(asked(nothing), None, "{nothing:?}");
        }
        let first = Asked {
            func: "before".into(),
            ver: "1.0".into(),
            ..Asked::default()
        };
        assert_eq!(asked(&["before", "1.0"]), Some(first.clone()));
        assert_eq!(asked(&["before", "1.0", "-", "false", "0"]), Some(first));
        let back = Asked {
            func: "after".into(),
            ver: "1.0".into(),
            from: Some("2.0".into()),
            back: true,
            rollback: true,
        };
        assert_eq!(asked(&["after", "1.0", "2.0", "true", "1"]), Some(back));
    }
}
