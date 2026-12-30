//! `speed-limits`: each device's download and upload limit, set on the All
//! devices page (`milkflint.sl_<mac>`, type `speed_limit`, `download` and
//! `upload` in kbit/s), put in place with tc.
//!
//! The limits sit on the local side, where a device's packets come into the
//! router and go out to it, so they hold whichever way the traffic then
//! goes: out of the internet port through Smart Queue, or into a VPN tunnel.
//! Each local network's ports (a bridge's: the LAN ports, each Wi-Fi
//! network, the mesh link; or the network's own device) get a clsact qdisc:
//!
//! - on the way out of a port (`egress`, what a device downloads) a packet
//!   for a limited device's MAC is redirected to the device's ifb
//!   (`sld<mac>`), whose CAKE holds it to the limit and sends it on out of
//!   the same port. The bridge's own queue (a subnet's speed limit) comes
//!   before, so a device's limit sits inside its subnet's;
//! - on the way in (`ingress`, what it uploads) a packet from its MAC goes
//!   to `slu<mac>` and back into the same port, then up through the bridge,
//!   where a subnet's limit takes it next (an ifb hands a packet back with
//!   tc skipped once: the port's, not the bridge's).
//!
//! Traffic between a device and the local networks (the router, other
//! devices, other subnets) is never limited: each limited device's chain
//! lets it pass before the redirect. Devices without a limit meet one u32
//! match per limited device on each port, nothing more; with no limit set,
//! nothing is put on any port. The software fast path still meets these
//! filters: the flow table hands what it forwards to a bridge (fw4 lists
//! bridges, not their ports), which sends it out of the port.
//!
//! Nothing is limited in access point mode (another router routes) or while
//! hardware offloading with WED is on (it forwards established connections
//! in hardware, past every queue: it wins, as over Smart Queue). The page
//! turns WED off when a limit is saved, and hardware flow offloading too.
//!
//! `/etc/init.d/milkflint-speed-limits` runs it at start, on a change to the
//! milkflint, network or firewall config, and the hotplug scripts when a
//! network comes up or a Wi-Fi interface appears (it joins its bridge a
//! moment later). A run that finds everything in place changes nothing.
//!
//! ```text
//! speed-limits [apply]   put the settings in place
//! speed-limits clear     take everything away (the service's stop)
//! speed-limits plan      what apply would do, without doing it
//! ```

pub mod model;
pub mod service;

use std::ffi::OsString;
use std::io::Write;

use milkflint_sys::{Host, Runner, block_on};

use service::Outcome;

const USAGE: &str = "usage: speed-limits [apply] | clear | plan\n";

fn say(out: &mut impl Write, text: &str) {
    out.write_all(text.as_bytes()).unwrap_or(());
}

/// What `plan` prints: the summary, then each batch under its program.
pub fn plan_text(o: &Outcome) -> String {
    let mut t = format!("summary: {}\n", o.plan.summary);
    match &o.steps {
        None => t.push_str("in place already\n"),
        Some(s) => {
            for (name, lines) in [("ip", &s.links), ("tc", &s.tc), ("ip", &s.unlinks)] {
                if !lines.is_empty() {
                    t.push_str("--- ");
                    t.push_str(name);
                    t.push('\n');
                    t.push_str(lines);
                }
            }
        }
    }
    t
}

/// The tool: exit 0 when it went in, 1 when a batch failed (the log says
/// why) or the settings can't be read, 2 for a wrong argument.
pub fn main(args: &[OsString], out: &mut impl Write, err: &mut impl Write) -> u8 {
    tool(&Host::system(), args, out, err)
}

fn tool<R: Runner>(
    host: &Host<R>,
    args: &[OsString],
    out: &mut impl Write,
    err: &mut impl Write,
) -> u8 {
    let cmd = args.first().map(|a| a.to_string_lossy().into_owned());
    let (clear, dry) = match cmd.as_deref() {
        None | Some("apply") => (false, false),
        Some("clear") => (true, false),
        Some("plan") => (false, true),
        Some(_) => {
            say(err, USAGE);
            return 2;
        }
    };
    block_on(service::locked_run(host, clear, dry)).map_or(1, |o| {
        if dry {
            say(out, &plan_text(&o));
        }
        u8::from(!o.errors.is_empty())
    })
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    reason = "tests"
)]
mod tests;
