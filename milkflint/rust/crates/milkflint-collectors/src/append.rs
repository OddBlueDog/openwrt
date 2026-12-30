//! Files that lines are added to for as long as the router runs: the logs
//! and the histories.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;

/// `path`, opened to add lines to (made if it's missing). A line that a
/// power cut or a full disk left half written is ended first, so it doesn't
/// take the next one with it.
pub(crate) fn open(path: &Path) -> io::Result<File> {
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .open(path)?;
    let mut last = *b"\n";
    // (there's no byte before the end of an empty file)
    if file.seek(SeekFrom::End(-1)).is_ok() {
        file.read_exact(&mut last)?;
    }
    if last != *b"\n" {
        file.write_all(b"\n")?;
    }
    Ok(file)
}

/// Adds `line`, its newline included, to `path`.
pub(crate) fn line(path: &Path, line: &str) -> io::Result<()> {
    open(path)?.write_all(line.as_bytes())
}
