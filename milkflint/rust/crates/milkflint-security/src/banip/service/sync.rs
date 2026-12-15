//! `banip-sync [all|networks|custom]`: what's around banIP kept in step.
//!
//! banIP's start at boot, root's crontab schedule, WireGuard's listen ports
//! in `ban_allowflag`, and the router's inside networks in the allowlist.
//! `custom` writes `banip.custom.feeds` again from banIP's catalogue and
//! the page's own feeds (for `uci-defaults`, as `banip.uc`'s
//! `sync_custom()`).

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::uci::Batch;
use milkflint_sys::{Cmd, Root, Runner, SystemClock, SystemRunner};
use milkflint_ubus::Bus;
use serde_json::Value;

use super::{ACTION, ALLOWLIST, Banip, Conf, INIT, MANAGED, NFT};
use crate::banip::model::lists::{self, Kind};
use crate::banip::model::{schedule, uc};

const CRONTAB: &str = "/etc/crontabs/root";
const CRON_INIT: &str = "/etc/init.d/cron";

pub(super) async fn sync_service<R: Runner + 'static>(banip: &Banip<R>, wanted: bool) {
    let on_boot = banip.succeeds(Cmd::new(INIT).arg("enabled")).await;
    if wanted && !on_boot {
        let _: bool = banip.succeeds(Cmd::new(INIT).arg("enable")).await;
    }
    if !wanted && on_boot {
        let _: bool = banip.succeeds(Cmd::new(INIT).arg("disable")).await;
    }
    let running = banip.succeeds(Cmd::new(INIT).arg("running")).await;
    if !wanted && (running || banip.table_loaded().await) {
        let _: bool = banip
            .succeeds(Cmd::new(INIT).arg("stop").timeout(Duration::from_secs(600)))
            .await;
        let _: bool = banip
            .succeeds(Cmd::new(NFT).args(["delete", "table", "inet", "banIP"]))
            .await;
    } else if wanted && !running {
        banip.start(Cmd::new(ACTION).arg("start"));
    }
}

async fn sync_crontab<R: Runner + 'static>(banip: &Banip<R>, conf: &Conf, wanted: bool) {
    let spec = if wanted {
        let sched = conf
            .text("milkflint", "banip", "schedule")
            .unwrap_or_else(|| "daily".into());
        let time = conf.text("milkflint", "banip", "time");
        let day = conf.text("milkflint", "banip", "day");
        schedule::cron_spec(Some(&sched), time.as_deref(), day.as_deref())
    } else {
        None
    };
    let old = banip.read(CRONTAB).unwrap_or_default();
    let text = schedule::crontab(&old, spec.as_deref());
    if text == old {
        return;
    }
    let _: bool = banip.write(CRONTAB, &text, 0o600);
    let _: bool = banip.succeeds(Cmd::new(CRON_INIT).arg("enable")).await;
    let _: bool = banip.succeeds(Cmd::new(CRON_INIT).arg("restart")).await;
}

async fn sync_allowflag<R: Runner + 'static>(banip: &Banip<R>, conf: &Conf, wanted: bool) {
    let ports = Banip::<R>::wireguard_ports(conf.pkg("network"));
    let managed = conf.list("milkflint", "banip", "managed_ports");
    let managed_udp = conf.text("milkflint", "banip", "managed_udp").as_deref() == Some("1");
    let now = conf.list("banip", "global", "ban_allowflag");
    let own: Vec<String> = now
        .iter()
        .filter(|t| !(managed.contains(t) || (*t == "udp" && managed_udp)))
        .cloned()
        .collect();
    let mut udp = false;
    let mut want = own.clone();
    if !ports.is_empty() {
        if !own.iter().any(|t| t == "udp") {
            want.push("udp".into());
            udp = true;
        }
        for p in &ports {
            if !want.contains(p) {
                want.push(p.clone());
            }
        }
    }
    // protocols first, as banIP's own examples have them
    let mut ordered: Vec<String> = want
        .iter()
        .filter(|t| *t == "tcp" || *t == "udp")
        .cloned()
        .collect();
    ordered.extend(want.iter().filter(|t| *t != "tcp" && *t != "udp").cloned());
    let text = ordered.join(" ");
    let added: Vec<String> = ports.iter().filter(|p| !own.contains(p)).cloned().collect();
    let changed = text != now.join(" ");
    if changed {
        let mut batch = Batch::new();
        if text.is_empty() {
            let _: &mut Batch = batch.delete("banip", "global", Some("ban_allowflag"));
        } else {
            let _: &mut Batch = batch.set("banip", "global", "ban_allowflag", &text);
        }
        if let Err(e) = batch.apply(&*banip.runner).await {
            tracing::warn!("banip-sync: saving ban_allowflag: {e}");
        }
    }
    if added.join(" ") != managed.join(" ") || udp != managed_udp {
        let mut batch = Batch::new();
        if !conf.has_section("milkflint", "banip") {
            let _: &mut Batch = batch.section("milkflint", "banip", "banip");
        }
        if added.is_empty() {
            let _: &mut Batch = batch.delete("milkflint", "banip", Some("managed_ports"));
        } else {
            let _: &mut Batch = batch.set_list_as_ucode(
                "milkflint",
                "banip",
                "managed_ports",
                &added,
                conf.pkg("milkflint")
                    .and_then(|p| p.get("banip", "managed_ports"))
                    .is_some(),
            );
        }
        let _: &mut Batch = batch.set(
            "milkflint",
            "banip",
            "managed_udp",
            if udp { "1" } else { "0" },
        );
        if let Err(e) = batch.apply(&*banip.runner).await {
            tracing::warn!("banip-sync: saving managed ports: {e}");
        }
    }
    if changed && wanted && banip.succeeds(Cmd::new(INIT).arg("running")).await {
        banip.start(Cmd::new(ACTION).arg("restart"));
    }
}

async fn sync_networks<R: Runner + 'static>(banip: &Banip<R>, conf: &Conf, bus: &Bus) {
    let old = banip.read(ALLOWLIST).unwrap_or_default();
    let before = lists::parse_list(&old);
    let marker = format!("{MANAGED}inside network ");
    let mut lines: Vec<String> = before
        .iter()
        .filter(|e| {
            !e.comment
                .as_deref()
                .unwrap_or_default()
                .starts_with(&marker)
                || e.kind == Kind::Comment
        })
        .map(|e| e.text.clone())
        .collect();
    let dump = Banip::<R>::dump(bus).await;
    for n in Banip::<R>::inside_networks(conf.pkg("firewall"), &dump) {
        let net = uc::template(n.get("net"));
        let iface = uc::template(n.get("iface"));
        lines.push(lists::format_entry(&net, Some(&format!("{marker}{iface}"))));
    }
    let text = if lines.is_empty() {
        String::new()
    } else {
        let mut t = lines.join("\n");
        t.push('\n');
        t
    };
    if text == old {
        return;
    }
    if !banip.write(ALLOWLIST, &text, 0o644) {
        tracing::warn!("banip-sync: could not save the inside networks");
        return;
    }
    // This CLI drops its runtime as soon as sync returns. Even for a
    // large table the kernel update must finish before then.
    let reply = banip
        .apply_list("allowlist", &before, &lists::parse_list(&text), false)
        .await;
    if reply
        .get("failed")
        .and_then(Value::as_u64)
        .is_some_and(|n| n != 0)
    {
        tracing::warn!("banip-sync: could not apply every inside network to the running allowlist");
    }
}

/// Runs `banip-sync` against `banip` and `bus`.
pub async fn run_with<R: Runner + 'static>(banip: &Banip<R>, bus: &Bus, what: &str) -> u8 {
    if what == "custom" {
        let _: &str = banip.sync_custom(false);
        return 0;
    }
    if !banip.installed() {
        return 0;
    }
    let conf = Conf::load(&banip.root, &["banip", "milkflint", "network", "firewall"]);
    let enabled = conf.text("banip", "global", "ban_enabled").as_deref() == Some("1");
    let wanted = enabled && conf.mode() != "ap";
    if what == "all" {
        sync_service(banip, wanted).await;
        sync_crontab(banip, &conf, wanted).await;
        if wanted {
            sync_allowflag(banip, &conf, wanted).await;
        }
    }
    if wanted {
        sync_networks(banip, &conf, bus).await;
    }
    0
}

/// CLI entrypoint for `/usr/libexec/milkflint/banip-sync [all|networks|custom]`.
pub fn main(args: &[OsString]) -> u8 {
    let what = args
        .first()
        .map_or_else(|| "all".to_owned(), |a| a.to_string_lossy().into_owned());
    let banip = Banip::new(Root::system(), SystemRunner, Arc::new(SystemClock));
    if what == "custom" {
        let _: &str = banip.sync_custom(false);
        return 0;
    }
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    rt.block_on(async move {
        let bus = Bus::start(Vec::new());
        let code = run_with(&banip, &bus, &what).await;
        bus.stop();
        code
    })
}
