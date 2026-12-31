//! What every MilkFlint feature shares: ucode value/JSON/sort/IP/base64
//! helpers, CGI framing, identifier validators, secrets that wipe themselves,
//! files written so a power cut never leaves half of one, and what keeps
//! failing logged once.

#![forbid(unsafe_code)]

use std::sync::{Mutex, MutexGuard, PoisonError};

pub mod b64;
pub mod cgi;
mod failing;
pub mod fs;
pub mod inet;
pub mod names;
mod secret;
pub mod uc;
pub mod uc_sort;
pub mod ucjson;

pub use failing::Failing;
pub use secret::SecretString;

/// Locks `m`, recovering from a poisoned mutex (a panicked call must not
/// poison the process's remaining calls).
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
use proptest as _;
#[cfg(test)]
use tempfile as _;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_outlives_a_panic_under_it() {
        let m = Mutex::new(1);
        let died = std::thread::scope(|s| {
            let held = s.spawn(|| {
                let _held = lock(&m);
                std::panic::resume_unwind(Box::new(()));
            });
            held.join().is_err()
        });
        assert!(died && m.is_poisoned());
        assert_eq!(*lock(&m), 1);
    }
}
