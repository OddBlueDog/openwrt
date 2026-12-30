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
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    write_with_counter(path, bytes, mode, &COUNTER)
}

fn write_with_counter(path: &Path, bytes: &[u8], mode: u32, counter: &AtomicU32) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (tmp, mut file) = create_temp(path, mode, counter)?;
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
    drop(File::open(dir).and_then(|d| d.sync_all()));
    Ok(())
}

/// Opens a new unique temporary file beside `path`, retrying on collisions.
fn create_temp(path: &Path, mode: u32, counter: &AtomicU32) -> io::Result<(PathBuf, File)> {
    for _ in 0..16 {
        let tmp = temp_name(path, counter.fetch_add(1, Ordering::Relaxed));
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
fn temp_name(path: &Path, count: u32) -> PathBuf {
    let raw = path
        .file_name()
        .map_or_else(|| "file".into(), |f| f.to_string_lossy());
    // Linux counts bytes, including for a name containing non-ASCII text.
    let name = raw.get(..raw.floor_char_boundary(120)).unwrap_or_default();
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
    fn a_multibyte_name_leaves_room_for_the_temporary_suffix() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("界".repeat(84)); // 252 of Linux's 255 bytes
        atomic_write(&path, b"saved", 0o600)?;
        assert_eq!(fs::read(&path)?, b"saved");
        assert!(temp_name(&path, u32::MAX).file_name().unwrap().len() <= 255);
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
    fn a_write_that_fails_leaves_the_old_file_and_nothing_else() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        // a folder can't be replaced by a file: the rename fails
        let taken = dir.path().join("taken");
        fs::create_dir_all(taken.join("inside"))?;
        assert!(atomic_write(&taken, b"x", 0o600).is_err());
        assert!(taken.join("inside").is_dir());
        assert_eq!(fs::read_dir(dir.path())?.count(), 1, "no temporary file");
        assert!(atomic_write(&dir.path().join("no/folder"), b"x", 0o600).is_err());
        // a name alone is in the folder the process is in (the crate's)
        assert!(atomic_write(Path::new("src"), b"x", 0o600).is_err());
        assert!(!fs::read_dir(".")?.flatten().any(|e| {
            let name = e.file_name();
            name.to_string_lossy().starts_with(".src.")
        }));
        Ok(())
    }

    #[test]
    #[cfg_attr(miri, ignore = "files: miri isolates the file system")]
    fn a_temporary_name_that_is_taken_is_passed_over() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("state");
        // Other tests can write files concurrently. Use our own sequence.
        let counter = AtomicU32::new(1);
        let at = |n| temp_name(&path, n);
        fs::write(at(1), "left")?;
        write_with_counter(&path, b"new", 0o600, &counter)?;
        assert_eq!(fs::read_to_string(&path)?, "new");
        assert_eq!(fs::read_to_string(at(1))?, "left");
        // it doesn't look for ever
        for n in 3..19 {
            fs::write(at(n), "left")?;
        }
        let full = write_with_counter(&path, b"newer", 0o600, &counter);
        assert_eq!(
            full.map_err(|e| e.kind()),
            Err(io::ErrorKind::AlreadyExists)
        );
        assert_eq!(fs::read_to_string(&path)?, "new");
        Ok(())
    }

    #[test]
    #[cfg_attr(miri, ignore = "files: miri isolates the file system")]
    fn missing_files_read_as_none() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        assert_eq!(read_optional(&dir.path().join("nope"))?, None);
        fs::write(dir.path().join("there"), "text")?;
        let there = read_optional(&dir.path().join("there"))?;
        assert_eq!(there.as_deref(), Some("text"));
        assert!(read_optional(dir.path()).is_err(), "a folder");
        assert!(FileLock::acquire(dir.path()).is_err());
        assert!(FileLock::try_acquire(dir.path()).is_err());
        Ok(())
    }
}
