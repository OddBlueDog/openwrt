//! Log lines for procd to hand to the system log: warnings and errors on
//! stderr (`procd_set_param stderr 1`: `daemon.err`), the rest on stdout
//! (`stdout 1`: `daemon.info`). `<name>: [warning: |error: ]message`, no
//! time or colours (logd stamps each line). `MILKFLINT_LOG` sets the level
//! (`info` by default; `debug` shows refused arguments and more).

use std::fmt;

use tracing::{Event, Level, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::writer::MakeWriterExt;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::registry::LookupSpan;

struct Line {
    feature: String,
}

impl<S, N> FormatEvent<S, N> for Line
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let tag = match *event.metadata().level() {
            Level::ERROR => "error: ",
            Level::WARN => "warning: ",
            _ => "",
        };
        write!(writer, "{}: {tag}", self.feature)?;
        ctx.field_format().format_fields(writer.by_ref(), event)?;
        writeln!(writer)
    }
}

/// Starts logging for `feature`.
pub(crate) fn init(feature: &str) {
    let filter =
        EnvFilter::try_from_env("MILKFLINT_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    // only ever called once per process: a second logger would be ignored
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(
            std::io::stderr
                .with_max_level(Level::WARN)
                .or_else(std::io::stdout),
        )
        .with_ansi(false)
        .event_format(Line {
            feature: feature.to_owned(),
        })
        .try_init()
        .unwrap_or(());
}
