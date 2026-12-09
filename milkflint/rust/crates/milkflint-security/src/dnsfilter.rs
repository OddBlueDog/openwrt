//! Feature "dnsfilter": the DNS filter's router side.
//!
//! The filter itself is `milkflint-dns` (`rust/dns/`); this is what runs
//! it: the `dnsfilter-monitor` daemon, which keeps the
//! redirect to the front only while the front answers, and the `dnsfilter`
//! tool the init and the schedule call (`prepare`, `update <why>`).

pub mod daemon;
pub mod devices;
pub mod model;
pub mod service;
pub mod update;
pub mod wire;

pub use service::objects;

use std::ffi::OsString;
use std::future::Future;
use std::io::Write;

use model::Why;
use service::Env;

const USAGE: &str =
    "usage: dnsfilter prepare | dnsfilter off | dnsfilter update <scheduled|retry|now>\n";

/// The `dnsfilter` tool.
///
/// `dnsfilter prepare`: the roles' directories and the front's settings,
/// before the init starts the front. `dnsfilter off`: no schedule (the
/// init, when the filter is not wanted). `dnsfilter update <why>`: one round
/// of updates; 0 when the index was replaced or kept as the round decided,
/// 1 when the round could not be made.
pub fn main(args: &[OsString], err: &mut dyn Write) -> u8 {
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let why = match words.as_slice() {
        ["prepare"] => None,
        ["off"] => {
            return block_on(|env| async move {
                env.sync_schedule(false).await;
                0
            });
        }
        ["update", "scheduled"] => Some(Why::Scheduled),
        ["update", "retry"] => Some(Why::Retry),
        ["update", "now"] => Some(Why::Now),
        _ => {
            drop(err.write_all(USAGE.as_bytes()));
            return 2;
        }
    };
    block_on(|env| async move {
        match why {
            None => {
                env.prepare().await;
                let _: String = env.write_settings(&env.tunnels());
                env.sync_schedule(true).await;
                0
            }
            Some(why) => match update::round(&env, why).await {
                update::Ended::Refused { .. } | update::Ended::Failed(_) => 1,
                _ => 0,
            },
        }
    })
}

/// Runs `work` on the router's [`Env`] to its end.
fn block_on<F, Fut>(work: F) -> u8
where
    F: FnOnce(Env) -> Fut,
    Fut: Future<Output = u8>,
{
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    rt.block_on(work(Env::system()))
}
