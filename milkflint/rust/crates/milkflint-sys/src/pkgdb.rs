//! OpenWrt installed package database readers (`/lib/apk/db/installed` and
//! `/usr/lib/opkg/status`).
//!
//! Parses full stanzas (delimited by blank lines) so field ordering inside an
//! apk block (`P:`, `A:`, `V:`, `U:`, ...) never breaks lookups, and ensures
//! a missing trailing newline on the final line is handled cleanly. A byte
//! that isn't UTF-8 (in one package's description) hides no other package.

use crate::Root;

/// APK installed database path.
pub const APK_INSTALLED: &str = "/lib/apk/db/installed";
/// Legacy OPKG status path.
pub const OPKG_STATUS: &str = "/usr/lib/opkg/status";

/// Returns the first value of `tag` (e.g. `"V:"`, `"U:"`) in `name`'s apk
/// stanza, or `None` if `name` is not installed or lacks that tag.
pub fn apk_field_in(db: &str, name: &str, tag: &str) -> Option<String> {
    let want = format!("P:{name}");
    for stanza in db.split("\n\n") {
        let mut lines = stanza.lines();
        if lines.any(|l| l == want) {
            return stanza
                .lines()
                .find_map(|l| l.strip_prefix(tag))
                .map(str::to_owned);
        }
    }
    None
}

/// Returns the installed apk version (`V:` line) of `name`, or `None`.
pub fn apk_version_in(db: &str, name: &str) -> Option<String> {
    apk_field_in(db, name, "V:")
}

/// Reads `/lib/apk/db/installed` under `root` and returns `name`'s `V:` value.
pub fn apk_version(root: &Root, name: &str) -> Option<String> {
    let db = root.read_lossy(APK_INSTALLED)?;
    apk_version_in(&db, name)
}

/// A package database's normalized text and the tag its package-name lines start with.
#[derive(Debug, Clone)]
pub struct Db {
    text: String,
    tag: &'static str,
}

impl Db {
    /// The installed package databases present under `root`, apk first.
    pub fn installed(root: &Root) -> Vec<Self> {
        [(APK_INSTALLED, "P:"), (OPKG_STATUS, "Package: ")]
            .into_iter()
            .filter_map(|(path, tag)| {
                root.read_lossy(path).map(|text| Self {
                    text: format!("\n{text}\n"),
                    tag,
                })
            })
            .collect()
    }

    /// Whether any of `names` is installed (exact whole-line match).
    pub fn has(&self, names: &[&str]) -> bool {
        names
            .iter()
            .any(|n| self.text.contains(&format!("\n{}{n}\n", self.tag)))
    }

    /// Whether any installed package's name begins with one of `prefixes`.
    pub fn has_prefix(&self, prefixes: &[&str]) -> bool {
        prefixes
            .iter()
            .any(|p| self.text.contains(&format!("\n{}{p}", self.tag)))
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
    fn parses_apk_stanzas_regardless_of_field_order() {
        let db = "C:Q1\nP:banip\nA:noarch\nV:1.9.2-r1\nU:https://example.com\n\nP:last\nV:2.0-r1";
        assert_eq!(apk_version_in(db, "banip").as_deref(), Some("1.9.2-r1"));
        assert_eq!(
            apk_field_in(db, "banip", "U:").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(apk_version_in(db, "last").as_deref(), Some("2.0-r1"));
        assert_eq!(apk_version_in(db, "banip-extra"), None);
    }

    #[test]
    fn db_handles_missing_trailing_newline() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/lib/apk/db"))?;
        std::fs::write(root.path(APK_INSTALLED), "P:wpad-mbedtls")?;
        let dbs = Db::installed(&root);
        assert_eq!(dbs.len(), 1);
        assert!(dbs.first().is_some_and(|d| d.has(&["wpad-mbedtls"])));
        assert!(!dbs.first().is_some_and(|d| d.has(&["wpad"])));
        assert!(dbs.first().is_some_and(|d| d.has_prefix(&["x", "wpad"])));
        assert!(!dbs.first().is_some_and(|d| d.has_prefix(&["pad"])));
        Ok(())
    }

    #[test]
    fn an_installed_packages_version() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::at(dir.path());
        assert_eq!(apk_version(&root, "banip"), None);
        root.mkdir_all("/lib/apk/db");
        std::fs::write(root.path(APK_INSTALLED), "P:banip\nV:1.9.2-r1\n")?;
        assert_eq!(apk_version(&root, "banip").as_deref(), Some("1.9.2-r1"));
        Ok(())
    }

    #[test]
    fn a_description_that_isnt_utf8_hides_no_package() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/lib/apk/db"))?;
        let db = b"P:odd\nV:1\nT:caf\xe9\n\nP:banip\nV:1.9.2-r1\n";
        std::fs::write(root.path(APK_INSTALLED), db)?;
        assert_eq!(apk_version(&root, "banip").as_deref(), Some("1.9.2-r1"));
        let dbs = Db::installed(&root);
        assert!(
            dbs.first()
                .is_some_and(|d| d.has(&["odd"]) && d.has(&["banip"]))
        );
        Ok(())
    }
}
