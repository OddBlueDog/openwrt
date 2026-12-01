//! Which wpad is installed, from the package database.
//!
//! apk's `/lib/apk/db/installed` (`P:<name>` lines) or opkg's status
//! (`Package: <name>`). Both wpad-basic and full wpad install
//! `/usr/sbin/wpad`, so the file says nothing.

use milkflint_sys::Root;
pub use milkflint_sys::pkgdb::Db;

/// Full wpad (802.11k/v/r, mesh).
pub const FULL_WPAD: &[&str] = &[
    "wpad-mbedtls",
    "wpad-openssl",
    "wpad-wolfssl",
    "wpad-mesh-mbedtls",
    "wpad-mesh-openssl",
    "wpad-mesh-wolfssl",
];
/// Prefixes of the cut-down ones (wpad-basic-mbedtls…).
pub const BASIC_WPAD: &[&str] = &["wpad-basic", "wpad-mini"];
/// Full hostapd without `wpa_supplicant`.
pub const FULL_HOSTAPD: &[&str] = &["hostapd-mbedtls", "hostapd-openssl", "hostapd-wolfssl"];

/// Full wpad there (`Some(true)`), the basic one (`Some(false)`), or no
/// database says (`None`). With `hostapd`, full hostapd counts too.
pub fn full_wpad(root: &Root, hostapd: bool) -> Option<bool> {
    for db in Db::installed(root) {
        if db.has(FULL_WPAD) {
            return Some(true);
        }
        if db.has_prefix(BASIC_WPAD) {
            return Some(false);
        }
        if hostapd && db.has(FULL_HOSTAPD) {
            return Some(true);
        }
    }
    None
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

    fn root_with(files: &[(&str, &str)]) -> (tempfile::TempDir, Root) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for (path, text) in files {
            let p = root.path(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
        }
        (dir, root)
    }

    #[test]
    fn which_wpad() {
        let (_d, apk) = root_with(&[("/lib/apk/db/installed", "C:x\nP:wpad-mbedtls\nV:1\n")]);
        assert_eq!(full_wpad(&apk, false), Some(true));
        let (_d, basic) = root_with(&[("/lib/apk/db/installed", "P:wpad-basic-mbedtls\nV:1\n")]);
        assert_eq!(full_wpad(&basic, false), Some(false));
        let (_d, hostapd) = root_with(&[(
            "/usr/lib/opkg/status",
            "Package: hostapd-openssl\nVersion: 1\n",
        )]);
        assert_eq!(
            (full_wpad(&hostapd, true), full_wpad(&hostapd, false)),
            (Some(true), None)
        );
        let (_d, none) = root_with(&[]);
        assert_eq!(full_wpad(&none, true), None);
        let (_d, partial) = root_with(&[("/lib/apk/db/installed", "P:wpad-mbedtls-extra\n")]);
        assert_eq!(full_wpad(&partial, true), None, "a whole name only");
    }
}
