//! The index file, mapped into memory.
//!
//! The front maps the index read-only and validates the bytes of the
//! mapping, so what was validated is what is looked into. The file sits
//! on tmpfs: no copy of it is made on the heap, no page of it is ever
//! read from flash, and a restarted front maps it again.
//!
//! The mapping is the project's one `unsafe` module. The argument for it:
//! the file is created once and never written again, in a directory that
//! only the service user can write to, and it is replaced by renaming
//! a new file over it, which leaves a mapping of the old one as it was.
//! So the bytes cannot change while they are borrowed, which is what
//! handing them out as a slice promises. What the argument cannot cover
//! is someone with the right to write there truncating the file: the
//! front then dies of SIGBUS, and the system's answer to a dead front is
//! the designed one (the redirect goes, DNS goes on unfiltered).
//!
//! Outside Linux or built without the `mmap` feature, the file is read into the heap
//! instead, with no `unsafe` at all: the kill-switch build.

use std::path::Path;

use crate::Error;

/// An index file's bytes, as they were when it was opened.
#[derive(Debug)]
pub struct Mapped {
    inner: inner::Inner,
}

impl AsRef<[u8]> for Mapped {
    fn as_ref(&self) -> &[u8] {
        self.bytes()
    }
}

impl Mapped {
    /// Maps the file at `path`, if it is at most `limit` bytes.
    ///
    /// # Errors
    ///
    /// [`Error::File`] if it cannot be opened or mapped,
    /// [`Error::TooLarge`] if it is longer than `limit`.
    pub fn open(path: &Path, limit: u64) -> Result<Self, Error> {
        Ok(Self {
            inner: inner::Inner::open(path, limit)?,
        })
    }

    /// The file's bytes.
    pub const fn bytes(&self) -> &[u8] {
        self.inner.bytes()
    }
}

#[cfg(all(target_os = "linux", feature = "mmap"))]
#[expect(
    unsafe_code,
    reason = "the index's memory mapping: the workspace's one exception"
)]
mod inner {
    use core::ffi::c_void;
    use core::num::NonZeroUsize;
    use core::ptr::NonNull;
    use std::fs::File;
    use std::path::Path;

    use nix::sys::mman::{MapFlags, ProtFlags, mmap, munmap};

    use crate::Error;

    /// A read-only mapping of a whole file, or nothing for an empty one.
    #[derive(Debug)]
    pub(super) struct Inner {
        mapping: Option<(NonNull<c_void>, NonZeroUsize)>,
    }

    impl Inner {
        pub(super) fn open(path: &Path, limit: u64) -> Result<Self, Error> {
            let failed = |source| Error::File {
                path: path.to_path_buf(),
                source,
            };
            let file = File::open(path).map_err(failed)?;
            let len = file.metadata().map_err(failed)?.len();
            if len > limit {
                return Err(Error::TooLarge {
                    path: path.to_path_buf(),
                    limit,
                });
            }
            let Some(len) = usize::try_from(len).ok().and_then(NonZeroUsize::new) else {
                // nothing to map; an empty file is no index, which the
                // validation that follows says
                return Ok(Self { mapping: None });
            };
            // SAFETY: the kernel picks the address (no MAP_FIXED), so the
            // mapping lies over no memory that Rust already owns; it is
            // read-only, of a file opened for reading, and of exactly the
            // length the file had.
            let start = unsafe {
                mmap(
                    None,
                    len,
                    ProtFlags::PROT_READ,
                    MapFlags::MAP_SHARED,
                    &file,
                    0,
                )
            }
            .map_err(|errno| failed(errno.into()))?;
            // the mapping holds the file; the descriptor is not needed
            drop(file);
            Ok(Self {
                mapping: Some((start, len)),
            })
        }

        pub(super) const fn bytes(&self) -> &[u8] {
            let Some((start, len)) = self.mapping else {
                return &[];
            };
            // SAFETY: `start` and `len` are a live mapping, made readable
            // above and unmapped only when `self` is dropped, which the
            // slice's borrow of `self` cannot outlive; a mapping is never
            // longer than `isize::MAX`; `u8` has no alignment to keep.
            // Its bytes do not change while borrowed: the file is never
            // written after it is made (the module's argument above).
            unsafe { core::slice::from_raw_parts(start.as_ptr().cast::<u8>(), len.get()) }
        }
    }

    impl Drop for Inner {
        fn drop(&mut self) {
            if let Some((start, len)) = self.mapping.take() {
                // SAFETY: what is unmapped is exactly the mapping made in
                // `open`, once; every slice of it borrowed `self`, so none
                // is left. A failure would leave the pages mapped, which
                // costs memory and nothing else.
                let _unmapped: Result<(), _> = unsafe { munmap(start, len.get()) };
            }
        }
    }
}

#[cfg(not(all(target_os = "linux", feature = "mmap")))]
mod inner {
    use std::path::Path;

    use crate::Error;

    /// The whole file, read into the heap.
    #[derive(Debug)]
    pub(super) struct Inner(Vec<u8>);

    impl Inner {
        pub(super) fn open(path: &Path, limit: u64) -> Result<Self, Error> {
            crate::file::read(path, limit).map(Self)
        }

        pub(super) const fn bytes(&self) -> &[u8] {
            self.0.as_slice()
        }
    }
}
