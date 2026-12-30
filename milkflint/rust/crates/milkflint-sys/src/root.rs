//! Files under a root: `/` on the router, a fixture folder in tests.

use std::io;
use std::path::{Path, PathBuf};

use milkflint_core::fs::{atomic_write, read_optional};

/// Where absolute paths are read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    base: PathBuf,
}

impl Default for Root {
    fn default() -> Self {
        Self::system()
    }
}

impl Root {
    /// The real file system.
    pub fn system() -> Self {
        Self {
            base: PathBuf::from("/"),
        }
    }

    /// Paths under `base` (a test's fixture folder).
    pub fn at(base: impl Into<PathBuf>) -> Self {
        Self { base: base.into() }
    }

    /// Where an absolute path really is.
    pub fn path(&self, abs: impl AsRef<Path>) -> PathBuf {
        let abs = abs.as_ref();
        self.base.join(abs.strip_prefix("/").unwrap_or(abs))
    }

    /// A file's text, `None` when it doesn't exist.
    ///
    /// # Errors
    /// Any other failure to read it.
    pub fn read(&self, abs: impl AsRef<Path>) -> io::Result<Option<String>> {
        read_optional(&self.path(abs))
    }

    /// A file's text, empty when it can't be read (most of `/proc` and
    /// `/sys`, where a missing file means "not on this router").
    pub fn read_or_empty(&self, abs: impl AsRef<Path>) -> String {
        self.read(abs).ok().flatten().unwrap_or_default()
    }

    /// A file's first line, trimmed (a `/sys` attribute).
    pub fn read_line(&self, abs: impl AsRef<Path>) -> Option<String> {
        let text = self.read(abs).ok().flatten()?;
        Some(text.lines().next().unwrap_or_default().trim().to_owned())
    }

    /// A file's bytes, `None` when it doesn't exist.
    ///
    /// # Errors
    /// Any other failure to read it.
    pub fn read_bytes(&self, abs: impl AsRef<Path>) -> io::Result<Option<Vec<u8>>> {
        match std::fs::read(self.path(abs)) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// A file's text, bytes that aren't UTF-8 replaced; `None` when it
    /// can't be read.
    pub fn read_lossy(&self, abs: impl AsRef<Path>) -> Option<String> {
        let bytes = self.read_bytes(abs).ok().flatten()?;
        Some(
            String::from_utf8(bytes)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
        )
    }

    /// Makes one folder, with `mode`; one that's there is left as it is.
    /// What needs it says so itself when it can't be made.
    pub fn mkdir(&self, abs: impl AsRef<Path>, mode: u32) {
        use std::os::unix::fs::DirBuilderExt as _;
        drop(std::fs::DirBuilder::new().mode(mode).create(self.path(abs)));
    }

    /// Makes a folder and those above it, as [`Root::mkdir`] does.
    pub fn mkdir_all(&self, abs: impl AsRef<Path>) {
        drop(std::fs::create_dir_all(self.path(abs)));
    }

    /// Removes a file, if it's there.
    pub fn remove(&self, abs: impl AsRef<Path>) {
        drop(std::fs::remove_file(self.path(abs)));
    }

    /// A folder's entries sorted by bytes, as ucode's `lsdir` gives them
    /// (it sorts with `strcmp`); empty when it doesn't exist.
    pub fn list(&self, abs: impl AsRef<Path>) -> Vec<String> {
        let Ok(dir) = std::fs::read_dir(self.path(abs)) else {
            return Vec::new();
        };
        let mut names: Vec<String> = dir
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Where a path really leads (`realpath`), `None` when it doesn't.
    pub fn real_path(&self, abs: impl AsRef<Path>) -> Option<String> {
        std::fs::canonicalize(self.path(abs))
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }

    /// Whether a program is there to run: a file, links followed, with any
    /// execute bit.
    pub fn is_executable(&self, abs: impl AsRef<Path>) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(self.path(abs))
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }

    /// Whether something is there.
    pub fn exists(&self, abs: impl AsRef<Path>) -> bool {
        self.path(abs).exists()
    }

    /// Where a symbolic link points.
    pub fn link_target(&self, abs: impl AsRef<Path>) -> Option<PathBuf> {
        std::fs::read_link(self.path(abs)).ok()
    }

    /// In a fixture, creating this directory simulates a full disk for
    /// atomic writes to one file. It survives retries and new cursors on
    /// the same fixture, independently of other tests and their writes.
    #[cfg(feature = "testing")]
    pub fn full_marker(&self, abs: impl AsRef<Path>) -> PathBuf {
        let abs = abs.as_ref();
        self.base
            .join(".full")
            .join(abs.strip_prefix("/").unwrap_or(abs))
    }

    #[cfg(feature = "testing")]
    fn check_space(&self, abs: &Path) -> io::Result<()> {
        if self.base != Path::new("/") && self.full_marker(abs).is_dir() {
            return Err(io::ErrorKind::StorageFull.into());
        }
        Ok(())
    }

    /// Writes a file whole (see [`atomic_write`]).
    ///
    /// # Errors
    /// As [`atomic_write`].
    pub fn write_atomic(&self, abs: impl AsRef<Path>, bytes: &[u8], mode: u32) -> io::Result<()> {
        #[cfg(feature = "testing")]
        self.check_space(abs.as_ref())?;
        atomic_write(&self.path(abs), bytes, mode)
    }

    /// Reads and parses a JSON file (`None` when missing or invalid JSON).
    pub fn read_json(&self, abs: impl AsRef<Path>) -> Option<serde_json::Value> {
        let text = self.read(abs).ok().flatten()?;
        serde_json::from_str(&text).ok()
    }

    /// Writes `value` as ucode `%J` JSON atomically (creating parent directories
    /// if missing).
    ///
    /// # Errors
    /// Directory creation or [`atomic_write`] error.
    pub fn write_json(
        &self,
        abs: impl AsRef<Path>,
        value: &serde_json::Value,
        mode: u32,
    ) -> io::Result<()> {
        #[cfg(feature = "testing")]
        self.check_space(abs.as_ref())?;
        let path = self.path(abs);
        path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        atomic_write(
            &path,
            milkflint_core::ucjson::to_string(value).as_bytes(),
            mode,
        )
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
    fn paths_stay_under_the_root() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/proc/sys"))?;
        std::fs::write(root.path("/proc/sys/x"), "42\nmore\n")?;
        assert_eq!(root.read_line("/proc/sys/x").as_deref(), Some("42"));
        assert_eq!(root.read("/proc/missing")?, None);
        assert_eq!(root.list("/proc"), vec!["sys".to_owned()]);
        assert_eq!(root.list("/nope"), Vec::<String>::new());
        Ok(())
    }

    #[test]
    fn json_and_bytes() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::at(dir.path());
        let state = serde_json::json!({ "up": true });
        root.write_json("/var/run/x/state.json", &state, 0o600)?;
        let text = root.read("/var/run/x/state.json")?;
        assert_eq!(text.as_deref(), Some("{ \"up\": true }"));
        assert_eq!(root.read_json("/var/run/x/state.json"), Some(state));
        root.write_atomic("/var/run/x/state.json", b"{", 0o600)?;
        assert_eq!(root.read_json("/var/run/x/state.json"), None);
        assert_eq!(root.read_bytes("/var/run/x/state.json")?, Some(vec![b'{']));
        assert_eq!(root.read_bytes("/var/run/none")?, None);
        assert!(root.read_bytes("/var/run").is_err(), "a folder");
        assert!(
            root.write_json("/var/run/x/state.json/y", &true.into(), 0o600)
                .is_err()
        );
        assert_eq!(root.read_or_empty("/var/run"), "");
        Ok(())
    }

    #[test]
    fn links_and_programs() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir()?;
        let root = Root::at(dir.path().canonicalize()?);
        root.mkdir_all("/bin");
        root.write_atomic("/bin/tool", b"", 0o755)?;
        root.write_atomic("/bin/text", b"", 0o644)?;
        std::os::unix::fs::symlink("tool", root.path("/bin/link"))?;
        assert!(root.is_executable("/bin/tool") && root.is_executable("/bin/link"));
        assert!(!root.is_executable("/bin/text") && !root.is_executable("/bin/none"));
        // a folder's execute bit lets one in, nothing is run
        std::os::unix::fs::symlink("bin", root.path("/sbin"))?;
        assert!(!root.is_executable("/bin") && !root.is_executable("/sbin"));
        assert_eq!(root.link_target("/bin/link"), Some(PathBuf::from("tool")));
        assert_eq!(root.link_target("/bin/tool"), None);
        let real = root.path("/bin/tool").to_string_lossy().into_owned();
        assert_eq!(root.real_path("/bin/link"), Some(real));
        assert_eq!(root.real_path("/bin/none"), None);
        assert_eq!(Root::default().path("/bin/sh"), PathBuf::from("/bin/sh"));
        let mode = std::fs::metadata(root.path("/bin/text"))?
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o644);
        Ok(())
    }

    #[test]
    fn folders_and_files_come_and_go() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir()?;
        let root = Root::at(dir.path());
        root.mkdir("/a/b", 0o700);
        assert!(!root.exists("/a"), "one level only");
        root.mkdir_all("/a/b");
        root.mkdir("/a/c", 0o700);
        root.mkdir("/a/c", 0o755);
        let mode = std::fs::metadata(root.path("/a/c"))?.permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "one that's there keeps its mode");
        std::fs::write(root.path("/a/f"), b"x\xffy")?;
        assert_eq!(root.read_lossy("/a/f").as_deref(), Some("x\u{fffd}y"));
        root.remove("/a/f");
        root.remove("/a/f");
        assert_eq!(root.read_lossy("/a/f"), None);
        Ok(())
    }
}
