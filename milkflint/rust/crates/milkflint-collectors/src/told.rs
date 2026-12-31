//! What fails again every few seconds is said once: a full `/tmp` would
//! otherwise take the system log with it.

use std::io;

use tracing::warn;

/// Whether a failure has been said.
#[derive(Debug, Default)]
pub(crate) struct Told(bool);

impl Told {
    /// Says that `what` failed, once until it has worked again.
    pub(crate) fn say(&mut self, what: &str, result: io::Result<()>) {
        let told = std::mem::replace(&mut self.0, result.is_err());
        if let Err(e) = result
            && !told
        {
            warn!("{what}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use milkflint_ubus::testing::Logged;

    use super::*;

    #[test]
    fn said_once_until_it_works_again() {
        let logged = Logged::by(env!("CARGO_CRATE_NAME"));
        let mut told = Told::default();
        let full = || Err(io::ErrorKind::StorageFull.into());
        for (result, lines) in [
            (Ok(()), 0),
            (full(), 1),
            (full(), 0),
            (Ok(()), 0),
            (full(), 1),
        ] {
            told.say("/tmp/x", result);
            assert_eq!(logged.lines().len(), lines);
        }
    }
}
