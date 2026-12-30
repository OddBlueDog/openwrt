//! `milkflintd serve <feature>`: one feature's ubus objects, in a process
//! of its own, until procd stops it (SIGTERM).

use std::io;
use std::time::Duration;

use milkflint_ubus::Bus;
use tokio::signal::unix::{SignalKind, signal};
use tracing::{error, info, warn};

use crate::daemons;
use crate::features::{self, Feature};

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
    let served = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(WORKERS)
        .max_blocking_threads(BLOCKING)
        .thread_name(format!("mf-{name}"))
        .enable_all()
        .build()
        .and_then(|runtime| runtime.block_on(until_stopped(feature)));
    if let Err(e) = &served {
        error!("no runtime or signal handlers: {e}");
    }
    u8::from(served.is_err())
}

async fn until_stopped(feature: &Feature) -> io::Result<()> {
    let stop = daemons::stop()?;
    let mut hangup = signal(SignalKind::hangup())?;
    // MILKFLINT_OBJECT_SUFFIX: served beside the objects' current owner
    // (rust/dev/ubus-selftest.sh runs a second one so)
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
    let serving = async {
        if bus.connected(Duration::from_secs(10)).await.is_ok() {
            info!("serving {}", names.join(", "));
        } else {
            warn!("not connected to ubusd yet: still trying");
        }
        while hangup.recv().await.is_some() {
            info!("reload asked: nothing to reload");
        }
    };
    tokio::select! {
        () = stop => {}
        () = serving => {}
    }
    bus.stop();
    info!("stopped");
    Ok(())
}
