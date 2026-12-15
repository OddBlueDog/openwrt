//! `mfdns-sys` against the real system: files in the build's own
//! temporary directory, the clock and the random source.

use std::path::PathBuf;

use mfdns_sys::{Error, file, random_u64};

/// A path of this test's own under the build's temporary directory.
fn scratch(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("mfdns-sys-{name}"))
}

#[test]
fn a_file_written_is_the_file_read() {
    let path = scratch("round-trip");
    let bytes: Vec<u8> = (0..200_000_u32)
        .map(|number| number.to_le_bytes()[0])
        .collect();
    file::write_atomically(&path, &bytes).unwrap();
    assert_eq!(file::read(&path, 200_000).unwrap(), bytes);
    // written again, it is the new bytes and nothing of the old
    file::write_atomically(&path, b"short").unwrap();
    assert_eq!(file::read(&path, 5).unwrap(), b"short");
    file::write_atomically(&path, b"").unwrap();
    assert_eq!(file::read(&path, 0).unwrap(), b"");
    // and no temporary file is left beside it
    let beside = scratch("round-trip.tmp");
    assert!(matches!(file::read(&beside, 1), Err(Error::File { .. })));
}

#[test]
fn an_index_is_readable_by_its_owner_alone() {
    use std::os::unix::fs::PermissionsExt;
    let path = scratch("private");
    // Interrupted marker write: its temporary must not block the next one.
    file::write_atomically(&scratch("private.tmp"), b"stale").unwrap();
    file::write_atomically(&path, b"holds a key").unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "{mode:o}");
}

#[test]
fn nothing_past_the_limit_is_read() {
    let path = scratch("limit");
    file::write_atomically(&path, &[7; 1000]).unwrap();
    assert_eq!(file::read(&path, 1000).unwrap().len(), 1000);
    assert_eq!(file::read(&path, u64::MAX).unwrap().len(), 1000);
    for limit in [0, 1, 999] {
        let error = file::read(&path, limit).unwrap_err();
        assert!(
            matches!(error, Error::TooLarge { limit: at, .. } if at == limit),
            "{error}"
        );
        assert!(
            error
                .to_string()
                .ends_with(&format!("larger than the {limit} bytes that may be read"))
        );
    }
}

#[test]
fn a_file_comes_in_pieces_that_add_up_to_it() {
    let path = scratch("pieces");
    // more than two pieces, and not a whole number of them
    let bytes: Vec<u8> = (0..150_001_u32)
        .map(|number| number.to_le_bytes()[1])
        .collect();
    file::write_atomically(&path, &bytes).unwrap();
    let mut read = Vec::new();
    let mut pieces = 0_u32;
    let total = file::read_in_pieces(&path, |piece| {
        assert!(!piece.is_empty() && piece.len() <= 64 * 1024);
        read.extend_from_slice(piece);
        pieces += 1;
    })
    .unwrap();
    assert_eq!(total, 150_001);
    assert_eq!(read, bytes);
    assert!(pieces >= 3, "{pieces} pieces");

    file::write_atomically(&path, b"").unwrap();
    assert_eq!(
        file::read_in_pieces(&path, |_| panic!("an empty file has no piece")).unwrap(),
        0
    );
}

#[test]
fn what_cannot_be_read_or_written_says_which_file() {
    let missing = scratch("missing").join("nowhere");
    for error in [
        file::read(&missing, 10).unwrap_err(),
        file::read_in_pieces(&missing, |_| {}).unwrap_err(),
        file::write_atomically(&missing, b"x").unwrap_err(),
    ] {
        assert!(matches!(error, Error::File { .. }), "{error}");
        assert!(
            error
                .to_string()
                .starts_with(&missing.display().to_string()),
            "{error}"
        );
    }
    // a directory is not a file to write over, and it is left as it was
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    assert!(matches!(
        file::write_atomically(&directory, b"x"),
        Err(Error::File { .. })
    ));
    assert!(directory.is_dir());
}

#[test]
fn a_file_renamed_and_removed() {
    let (from, to) = (scratch("rename-from"), scratch("rename-to"));
    file::write_atomically(&from, b"index").unwrap();
    file::write_atomically(&to, b"old").unwrap();
    file::rename(&from, &to).unwrap();
    assert_eq!(file::read(&to, 10).unwrap(), b"index");
    assert!(matches!(file::read(&from, 10), Err(Error::File { .. })));
    // a rename of what is not there names it
    let error = file::rename(&from, &to).unwrap_err();
    assert!(
        error.to_string().starts_with(&from.display().to_string()),
        "{error}"
    );
    // removed, and removed again: not there is removed
    file::remove(&to).unwrap();
    file::remove(&to).unwrap();
    assert!(matches!(file::read(&to, 10), Err(Error::File { .. })));
    // a directory is not a file to remove
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    assert!(matches!(file::remove(&directory), Err(Error::File { .. })));
}

#[test]
fn the_clock_starts_at_zero_and_never_steps_back() {
    let clock = mfdns_sys::clock::Clock::start();
    let first = clock.now();
    assert!(first < core::time::Duration::from_secs(1), "{first:?}");
    let mut last = first;
    for _ in 0..1000 {
        let now = clock.now();
        assert!(now >= last);
        last = now;
    }
    // a copy reads the same clock
    let copy = clock;
    assert!(copy.now() >= last);
}

#[test]
fn the_random_source_gives_different_numbers() {
    let drawn: std::collections::BTreeSet<u64> = (0..32).map(|_| random_u64().unwrap()).collect();
    assert_eq!(drawn.len(), 32);
}

#[test]
fn a_failed_writer_or_verifier_leaves_the_previous_file_and_no_temporary() {
    use std::io::Write;
    let path = scratch("stream");
    file::write_atomically(&path, b"old").unwrap();
    let temporary = scratch("stream.tmp");
    for fail_write in [false, true] {
        let refuse = || Error::TooLarge {
            path: path.clone(),
            limit: 1,
        };
        let result = file::write_atomically_with(
            &path,
            |out| {
                out.write_all(b"partial").unwrap();
                if fail_write { Err(refuse()) } else { Ok(()) }
            },
            |pending, ()| {
                assert_eq!(file::read(pending, 10).unwrap(), b"partial");
                Err(refuse())
            },
        );
        assert!(result.is_err());
        assert_eq!(file::read(&path, 10).unwrap(), b"old");
        assert!(!temporary.exists());
    }
}
