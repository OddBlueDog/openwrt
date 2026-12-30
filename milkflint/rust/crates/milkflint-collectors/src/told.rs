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
pub(crate) mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tracing::span::{Attributes, Id, Record};
    use tracing::subscriber::{DefaultGuard, set_default};
    use tracing::{Event, Metadata, Subscriber};

    use super::*;

    /// Counts the lines this crate logs on this thread while it's kept.
    #[derive(Debug)]
    pub(crate) struct Logged(
        Arc<AtomicUsize>,
        #[allow(dead_code, reason = "kept")] DefaultGuard,
    );

    #[derive(Debug)]
    struct Counter(Arc<AtomicUsize>);

    impl Subscriber for Counter {
        fn enabled(&self, line: &Metadata<'_>) -> bool {
            // (not what the ubus client says)
            line.target().starts_with(env!("CARGO_CRATE_NAME"))
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, _: &Event<'_>) {
            let _ = self.0.fetch_add(1, Ordering::Relaxed);
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    impl Logged {
        pub(crate) fn count() -> Self {
            let n = Arc::new(AtomicUsize::new(0));
            Self(Arc::clone(&n), set_default(Counter(n)))
        }

        pub(crate) fn lines(&self) -> usize {
            self.0.load(Ordering::Relaxed)
        }
    }

    #[test]
    fn said_once_until_it_works_again() {
        let logged = Logged::count();
        let mut told = Told::default();
        let full = || Err(io::ErrorKind::StorageFull.into());
        for (result, lines) in [
            (Ok(()), 0),
            (full(), 1),
            (full(), 1),
            (Ok(()), 1),
            (full(), 2),
        ] {
            told.say("/tmp/x", result);
            assert_eq!(logged.lines(), lines);
        }
    }
}
