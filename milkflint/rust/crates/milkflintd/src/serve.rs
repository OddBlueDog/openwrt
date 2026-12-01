//! `milkflintd serve <feature>`: one feature's ubus objects, in a process
//! of its own, until procd stops it (SIGTERM).

use std::time::Duration;

use milkflint_ubus::Bus;
use tokio::signal::unix::{SignalKind, signal};
use tracing::{error, info, warn};

use crate::features;

/// Worker threads per feature: calls are mostly short reads, and the
/// runtime moves blocking work (programs, slow files) off them.
const WORKERS: usize = 2;
/// Threads for blocking work, per feature.
const BLOCKING: usize = 8;

pub(crate) fn serve(name: &str) -> u8 {
    crate::log::init(name);
    let Some(feature) = features::find(name) else {
        error!("no such feature (milkflintd features lists them)");
        return 2;
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(WORKERS)
        .max_blocking_threads(BLOCKING)
        .thread_name(format!("mf-{name}"))
        .enable_all()
        .build();
    let runtime = match runtime {
        Ok(rt) => rt,
        Err(e) => {
            error!("no runtime: {e}");
            return 1;
        }
    };
    runtime.block_on(async move {
        let mut term = match (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) {
            (Ok(t), Ok(i)) => (t, i),
            (Err(e), _) | (_, Err(e)) => {
                error!("signals: {e}");
                return 1;
            }
        };
        let mut hangup = signal(SignalKind::hangup()).ok();
        // MILKFLINT_OBJECT_SUFFIX: served beside the objects' current owner
        // (rust/dev/parity compares the two)
        let suffix = std::env::var("MILKFLINT_OBJECT_SUFFIX").unwrap_or_default();
        let objects: Vec<_> = (feature.objects)()
            .into_iter()
            .map(|o| {
                let renamed = format!("{}{suffix}", o.name());
                o.renamed(renamed)
            })
            .collect();
        let names: Vec<String> = objects.iter().map(|o| o.name().to_owned()).collect();
        let bus = Bus::start(objects);
        let shutting_down = tokio::select! {
            res = bus.connected(Duration::from_secs(10)) => {
                if res.is_ok() {
                    info!("serving {}", names.join(", "));
                } else {
                    warn!("not connected to ubusd yet: still trying");
                }
                false
            }
            _ = term.0.recv() => true,
            _ = term.1.recv() => true,
        };
        if !shutting_down {
            loop {
                tokio::select! {
                    _ = term.0.recv() => break,
                    _ = term.1.recv() => break,
                    Some(()) = async { match hangup.as_mut() { Some(h) => h.recv().await, None => None } } => {
                        info!("reload asked: nothing to reload");
                    }
                }
            }
        }
        bus.stop();
        info!("stopped");
        0
    })
}
