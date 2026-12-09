//! An allocator that counts what each thread asks of it, for the tests
//! that no lookup allocates:
//! the front's state machine (`mfdns-front/tests/no_alloc.rs`) and the
//! system calls the front makes for a lookup (`tests/no_alloc.rs` here).
//!
//! A test program includes this file and so makes it the whole
//! program's allocator. The count is the calling thread's alone, so the
//! test harness's own threads do not disturb it.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::Cell;
use std::alloc::System;

std::thread_local! {
    /// How many times this thread asked the allocator for memory.
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

/// The system's allocator, counting what each thread asks of it.
struct Counting;

fn count() {
    // a thread on its way out no longer has the counter: not a test's
    ALLOCATIONS
        .try_with(|count| count.set(count.get().saturating_add(1)))
        .unwrap_or_default();
}

// SAFETY: every call is handed to the system's allocator unchanged, which
// keeps the contract; the counter is a thread-local cell that allocates
// nothing itself.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller's contract, passed on as it is
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: as above
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, old: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        // SAFETY: as above
        unsafe { System.realloc(old, layout, size) }
    }

    unsafe fn dealloc(&self, old: *mut u8, layout: Layout) {
        // SAFETY: as above
        unsafe { System.dealloc(old, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// How many times this thread has asked for memory so far.
pub(crate) fn allocations() -> u64 {
    ALLOCATIONS.with(Cell::get)
}
