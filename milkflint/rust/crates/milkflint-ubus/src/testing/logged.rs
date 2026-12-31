//! What a test has written to the log.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, set_default};
use tracing::{Event, Metadata, Subscriber};

type Lines = Arc<Mutex<Vec<String>>>;

/// The lines one crate logs on this thread while it's kept.
#[derive(Debug)]
pub struct Logged {
    lines: Lines,
    #[allow(dead_code, reason = "kept")]
    guard: DefaultGuard,
}

impl Logged {
    /// Those of `name`: `env!("CARGO_CRATE_NAME")` for the crate under test.
    #[must_use]
    pub fn by(name: &'static str) -> Self {
        let lines = Lines::default();
        let log = Log {
            name,
            lines: Arc::clone(&lines),
        };
        Self {
            lines,
            guard: set_default(log),
        }
    }

    /// Those since the last look.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        std::mem::take(&mut self.lines.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

struct Log {
    name: &'static str,
    lines: Lines,
}

/// An event's message, without its other fields.
struct Message(String);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for Log {
    fn enabled(&self, line: &Metadata<'_>) -> bool {
        line.target().split("::").next() == Some(self.name)
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut message = Message(String::new());
        event.record(&mut message);
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(message.0);
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}
