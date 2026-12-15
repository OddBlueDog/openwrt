//! Files: read within a limit, and written so that a reader sees the old
//! file or the new one, never half of either.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::Error;

/// How much of a file is read at a time: enough to keep the system calls
/// few, little enough to stay in the cache.
const PIECE: usize = 64 * 1024;

fn failed(path: &Path) -> impl FnOnce(std::io::Error) -> Error {
    |source| Error::File {
        path: path.to_path_buf(),
        source,
    }
}

/// Reads `path` whole, if it is at most `limit` bytes.
///
/// # Errors
///
/// [`Error::File`] if it cannot be read, [`Error::TooLarge`] if it is
/// longer than `limit`: nothing of a file that large is kept.
pub fn read(path: &Path, limit: u64) -> Result<Vec<u8>, Error> {
    let file = File::open(path).map_err(failed(path))?;
    let mut bytes = Vec::new();
    // one byte past the limit is enough to know that there is more
    let _: usize = file
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(failed(path))?;
    if u64::try_from(bytes.len()).is_ok_and(|len| len <= limit) {
        Ok(bytes)
    } else {
        Err(Error::TooLarge {
            path: path.to_path_buf(),
            limit,
        })
    }
}

/// Reads `path` from start to end, handing each piece to `take` as it
/// comes, and returns how many bytes there were.
///
/// Nothing of the file is held after its piece has been taken, so a list
/// of any size is read in the same memory.
///
/// # Errors
///
/// [`Error::File`] if it cannot be read; the pieces up to there were
/// handed over.
pub fn read_in_pieces(path: &Path, mut take: impl FnMut(&[u8])) -> Result<u64, Error> {
    let mut file = File::open(path).map_err(failed(path))?;
    let mut buffer = vec![0_u8; PIECE];
    let mut total = 0_u64;
    loop {
        let count = file.read(&mut buffer).map_err(failed(path))?;
        if count == 0 {
            return Ok(total);
        }
        take(buffer.get(..count).unwrap_or_default());
        total = total.saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
    }
}

/// The name a file is written under until it is whole: its own, with
/// `.tmp` after it, in the same directory so that the rename stays on one
/// filesystem.
fn temporary(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

/// Writes `bytes` as the whole of `path`, readable by its owner alone.
///
/// The bytes go to a temporary file beside it, which takes the name only
/// once all of them are on storage. Whoever opens `path` meanwhile, or
/// after a crash half way, gets the file that was there before.
///
/// # Errors
///
/// [`Error::File`] if any step fails; `path` is then as it was.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    // The marker has a single writer. A crash may have left its private
    // sibling behind. Unlink it rather than truncating a pre-existing inode.
    remove(&temporary(path))?;
    write_atomically_with(
        path,
        |out| out.write_all(bytes).map_err(failed(path)),
        |_, ()| Ok(()),
    )
}

/// Stream a new file into a private sibling and verify the flushed
/// contents before publication. The caller must serialize writers to
/// this path and remove an abandoned `.tmp` after a killed writer.
///
/// # Errors
/// The writer's or verifier's error, or [`Error::File`] for a failed
/// create, flush, sync or rename. None replaces the destination.
pub fn write_atomically_with<T, E: From<Error>>(
    path: &Path,
    write: impl FnOnce(&mut File) -> Result<T, E>,
    verify: impl FnOnce(&Path, &T) -> Result<(), E>,
) -> Result<T, E> {
    let temporary = temporary(path);
    // Never truncate an inode that another process may still have mapped.
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(failed(path))?;
    let result = (|| {
        let value = write(&mut file)?;
        file.flush().map_err(failed(path))?;
        verify(&temporary, &value)?;
        file.sync_all().map_err(failed(path))?;
        fs::rename(&temporary, path).map_err(failed(path))?;
        Ok(value)
    })();
    if result.is_err() {
        drop(fs::remove_file(&temporary));
    }
    result
}

/// Gives the file at `from` the name `to`, in place of any file there.
///
/// # Errors
///
/// [`Error::File`] (naming `from`) if it cannot be renamed.
pub fn rename(from: &Path, to: &Path) -> Result<(), Error> {
    fs::rename(from, to).map_err(failed(from))
}

/// Removes the file at `path`; a file that is not there is removed
/// already.
///
/// # Errors
///
/// [`Error::File`] if it is there and cannot be removed.
pub fn remove(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(failed(path)(error)),
        Ok(()) | Err(_) => Ok(()),
    }
}
