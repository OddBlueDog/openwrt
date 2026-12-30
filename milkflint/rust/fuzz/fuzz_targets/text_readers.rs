//! The router's own text files and other programs' output, one reader (or
//! the few for one file) by the first byte.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_collectors::logs::model as logs;
use milkflint_network::{
    connections::model as conn, core_stats::model as cores, openvpn::status, upnp,
};
use milkflint_security::{banip::model::monitor, device_control::model as dc};
use milkflint_sys::{resolv, tz};
use milkflint_system::dashboard::metrics as m;
use milkflint_wireless::{mesh, phy, radar::model as radar, wifi::model as wifi};
fuzz_target!(|data: &[u8]| {
    let Some((k, d)) = data.split_first() else {
        return;
    };
    let text = String::from_utf8_lossy(d);
    let t = text.as_ref();
    match k % 12 {
        0 => {
            let p = conn::parse(t, &conn::Where::default(), true);
            assert!(p.total >= 0);
        }
        1 => {
            let z = tz::Tz::parse(t);
            for u in [
                0,
                1_700_000_000,
                i64::from(i32::MAX),
                i64::MAX,
                i64::MIN,
                -1,
            ] {
                let _ = (z.offset(u), z.local(u).ctime());
            }
        }
        2 => {
            let _ = (radar::parse_reports(t), radar::dfs_states(t, 1_700_000_000));
        }
        3 => {
            let mut w = monitor::Monitor::start(serde_json::from_str(t).ok(), 1_700_000_000);
            w.advance(1_700_100_000);
            let _ = w.text();
        }
        4 => {
            let mut w = monitor::Monitor::start(None, 1_700_000_000);
            for l in t.lines() {
                let _ = w.on_line(l);
            }
            let _ = w.text();
        }
        5 => {
            let _ = (
                m::parse_proc_stat_cpu(d),
                m::parse_proc_meminfo(d),
                m::parse_default_route(d),
                m::parse_conntrack_count(d),
            );
            m::scan_proc_net_dev(d, |_, _, _| ());
        }
        6 => {
            let _ = (
                cores::cpu_times(t),
                cores::cpu_list(t),
                cores::cpu_mask(t),
                cores::cpus_allowed(t),
                cores::interrupts(t),
                cores::rss_table("eth0", t),
                cores::user_names(t),
                cores::command_line(t),
            );
        }
        7 => {
            let _ = (
                status::server_status(t),
                status::connection(t, "x"),
                status::problem(t, "x", true),
            );
        }
        8 => {
            let _ = (
                upnp::mappings(t, 1),
                upnp::pinholes(t, 1),
                resolv::nameservers(t),
                dc::parse_nlbw_totals(t),
            );
        }
        9 => {
            let _ = (
                wifi::regdb_countries(d),
                wifi::regdb_rules(d, "GB"),
                wifi::muru_flags(t),
                wifi::twt_status(t),
                wifi::conf_options(t),
                phy::radar_channels(t),
                wifi::radar_event(t),
                wifi::vht_dim(t, "SU-BEAMFORMER"),
            );
        }
        10 => {
            let _ = (
                mesh::station_signals(t),
                logs::wifi::queued(d),
                logs::wifi::phy_queued(d),
                logs::wifi::sleep_of(d),
                logs::wifi::airtime_of(d),
                logs::wifi::survey(d),
                logs::wifi::twt_count(d),
                logs::wifi::mu_counters(d),
            );
        }
        _ => {
            for l in d.split(|b| *b == b'\n') {
                let _ = (logs::lines::check_line(l), logs::lines::without_epoch(l));
            }
        }
    }
});
