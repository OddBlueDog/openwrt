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

    /// Whether a program is there to run (`access(path, X_OK)` as root:
    /// any execute bit, links followed).
    pub fn is_executable(&self, abs: impl AsRef<Path>) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(self.path(abs)).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }

    /// Whether something is there.
    pub fn exists(&self, abs: impl AsRef<Path>) -> bool {
        self.path(abs).exists()
    }

    /// Where a symbolic link points.
    pub fn link_target(&self, abs: impl AsRef<Path>) -> Option<PathBuf> {
        std::fs::read_link(self.path(abs)).ok()
    }

    /// Writes a file whole (see [`atomic_write`]).
    ///
    /// # Errors
    /// As [`atomic_write`].
    pub fn write_atomic(&self, abs: impl AsRef<Path>, bytes: &[u8], mode: u32) -> io::Result<()> {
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
        let path = self.path(abs);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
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
}
