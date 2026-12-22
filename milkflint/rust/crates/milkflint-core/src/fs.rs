//! Files written whole or not at all, and locks the kernel lets go of when
//! their holder dies.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Writes `bytes` to `path` so a reader (or a power cut) sees the old file
/// or the new one, never part of one: a temporary file in the same folder,
/// written, synced, given `mode`, then renamed over the old.
///
/// # Errors
/// The folder can't be written, or the disk is full.
pub fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (tmp, mut file) = create_temp(path, mode)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        drop(fs::remove_file(&tmp));
        return result;
    }
    // the rename itself, through a power cut (best-effort on fs that forbid dir fsync)
    if let Ok(d) = File::open(dir) {
        drop(d.sync_all());
    }
    Ok(())
}

/// Opens a new unique temporary file beside `path`, retrying on collisions.
fn create_temp(path: &Path, mode: u32) -> io::Result<(PathBuf, File)> {
    for _ in 0..16 {
        let tmp = temp_name(path);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)
        {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique temporary file",
    ))
}

/// `.<name>.<pid>.<n>.tmp` beside `path` (bounded well below Linux `NAME_MAX`).
fn temp_name(path: &Path) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let raw = path
        .file_name()
        .map_or_else(|| "file".into(), |f| f.to_string_lossy());
    let name: String = raw.chars().take(120).collect();
    path.with_file_name(format!(".{name}.{}.{count}.tmp", std::process::id()))
}

/// An exclusive lock on a file (`flock`): released when dropped, and by the
/// kernel when the process dies, so a crash never leaves a stale lock.
#[derive(Debug)]
pub struct FileLock {
    file: File,
}

impl FileLock {
    /// Waits for the lock on `path` (made if missing).
    ///
    /// # Errors
    /// The file can't be opened or locked.
    pub fn acquire(path: &Path) -> io::Result<Self> {
        let file = Self::open(path)?;
        file.lock()?;
        Ok(Self { file })
    }

    /// The lock if it's free now, `None` if another holds it.
    ///
    /// # Errors
    /// The file can't be opened, or locking fails for another reason.
    pub fn try_acquire(path: &Path) -> io::Result<Option<Self>> {
        let file = Self::open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { file })),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(e)) => Err(e),
        }
    }

    /// Whether another holds the lock on `path` now. Two that ask at the
    /// same moment don't take each other for a holder.
    pub fn held(path: &Path) -> bool {
        File::open(path)
            .is_ok_and(|file| matches!(file.try_lock_shared(), Err(fs::TryLockError::WouldBlock)))
    }

    fn open(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        drop(self.file.unlock());
    }
}

/// A file's text, or `None` when it doesn't exist.
///
/// # Errors
/// Any other failure to read it.
pub fn read_optional(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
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
    #[cfg_attr(miri, ignore = "files: miri isolates the file system")]
    fn writes_whole_files_with_their_mode() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("state.json");
        atomic_write(&path, b"{\"a\":1}", 0o600)?;
        atomic_write(&path, b"{\"a\":2}", 0o640)?;
        assert_eq!(fs::read_to_string(&path)?, "{\"a\":2}");
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o640);
        // no temporary file left behind
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    #[cfg_attr(miri, ignore = "files: miri isolates the file system")]
    fn a_held_lock_is_busy_until_dropped() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("lock");
        let held = FileLock::acquire(&path)?;
        assert!(FileLock::try_acquire(&path)?.is_none());
        assert!(FileLock::held(&path));
        drop(held);
        let asking = File::open(&path)?;
        asking.try_lock_shared()?;
        assert!(!FileLock::held(&path), "only asked about");
        drop(asking);
        assert!(!FileLock::held(&dir.path().join("none")));
        assert!(FileLock::try_acquire(&path)?.is_some());
        Ok(())
    }

    #[test]
    #[cfg_attr(miri, ignore = "files: miri isolates the file system")]
    fn missing_files_read_as_none() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        assert_eq!(read_optional(&dir.path().join("nope"))?, None);
        Ok(())
    }
}
