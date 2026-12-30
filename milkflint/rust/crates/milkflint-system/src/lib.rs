//! System helpers. Each command-line tool keeps the exact interface of the
//! C or ucode program it replaces (arguments, output, exit codes), so the
//! scripts calling it under `/usr/libexec/milkflint/` don't change.

#![forbid(unsafe_code)]

pub mod bcrypt;
pub mod dashboard;
pub mod language;
pub mod maintenance;
pub mod pkg_update;
pub mod rtprio;
pub mod storage;
pub mod themes;
pub mod upgrade;
pub mod ups;
pub mod usb_internet;

/// `perror()`'s text for an OS error: Rust's message without its
/// "(os error N)" suffix.
pub(crate) fn os_message(e: &std::io::Error) -> String {
    let text = e.to_string();
    match text.rfind(" (os error ") {
        Some(at) => text.get(..at).unwrap_or(&text).to_owned(),
        None => text,
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::path::PathBuf;

    use milkflint_sys::Root;

    /// Whether this is the container the tests also run in, where one may
    /// look at the real system: nothing there is anybody's.
    pub(crate) fn may_touch_the_system() -> bool {
        std::env::var_os("MILKFLINT_LINUX").is_some()
    }

    #[test]
    fn errors_read_as_perror_says_them() {
        let missing = std::io::Error::from_raw_os_error(2);
        assert_eq!(super::os_message(&missing), "No such file or directory");
        let ours = std::io::Error::other("no such package");
        assert_eq!(super::os_message(&ours), "no such package");
    }

    /// Keeps a file from being written while it's held, even as root.
    #[derive(Debug)]
    pub(crate) struct NoWrites(PathBuf);

    impl NoWrites {
        pub(crate) fn to(root: &Root, file: &str) -> Self {
            let marker = root.full_marker(file);
            std::fs::create_dir_all(&marker).unwrap();
            Self(marker)
        }
    }

    impl Drop for NoWrites {
        fn drop(&mut self) {
            std::fs::remove_dir(&self.0).unwrap_or(());
        }
    }
}
