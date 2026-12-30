//! `banip-sync [all|networks|custom]`: what's around banIP kept in step.
//!
//! banIP's start at boot, root's crontab schedule, WireGuard's listen ports
//! in `ban_allowflag`, and the router's inside networks in the allowlist.
//! `custom` writes `banip.custom.feeds` again from banIP's catalogue and
//! the page's own feeds (for `uci-defaults`, as `banip.uc`'s
//! `sync_custom()`).

use std::ffi::OsString;
use std::time::Duration;

use milkflint_sys::uci::{self, Batch};
use milkflint_sys::{Cmd, Host, Runner, block_on};
use milkflint_ubus::Bus;
use serde_json::Value;

use super::{ACTION, ALLOWLIST, Banip, Conf, INIT, MANAGED, NFT};
use crate::banip::model::lists::{self, Kind};
use crate::banip::model::{schedule, uc};
use crate::{crontab, redirect};

pub(super) async fn sync_service<R: Runner + 'static>(banip: &Banip<R>, wanted: bool) {
    let on_boot = banip.succeeds(Cmd::new(INIT).arg("enabled")).await;
    if wanted && !on_boot {
        let _: bool = banip.succeeds(Cmd::new(INIT).arg("enable")).await;
    }
    if !wanted && on_boot {
        let _: bool = banip.succeeds(Cmd::new(INIT).arg("disable")).await;
    }
    let loaded = banip.table_loaded().await;
    if !wanted && (loaded || banip.succeeds(Cmd::new(INIT).arg("running")).await) {
        let _: bool = banip
            .succeeds(Cmd::new(INIT).arg("stop").timeout(Duration::from_secs(600)))
            .await;
        let _: bool = banip
            .succeeds(Cmd::new(NFT).args(["delete", "table", "inet", "banIP"]))
            .await;
    } else if wanted
        && !loaded
        && !banip
            .succeeds(Cmd::new(INIT).args(["running", "banip-service"]))
            .await
    {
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
    let line = spec.as_deref().map(schedule::line);
    crontab::sync(banip, schedule::BLOCK, line.as_deref()).await;
}

async fn sync_allowflag<R: Runner + 'static>(banip: &Banip<R>, conf: &Conf) {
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
    // in one save: the ports opened, and that they are MilkFlint's to close
    let mut batch = Batch::new();
    if changed {
        if text.is_empty() {
            let _: &mut Batch = batch.delete("banip", "global", Some("ban_allowflag"), true);
        } else {
            let _: &mut Batch = batch.set("banip", "global", "ban_allowflag", &text);
        }
    }
    if added.join(" ") != managed.join(" ") || udp != managed_udp {
        if !conf.has_section("milkflint", "banip") {
            let _: &mut Batch = batch.section("milkflint", "banip", "banip");
        }
        let present = conf
            .pkg("milkflint")
            .and_then(|p| p.get("banip", "managed_ports"))
            .is_some();
        let _: &mut Batch =
            batch.set_list_as_ucode("milkflint", "banip", "managed_ports", &added, present);
        let _: &mut Batch = batch.set(
            "milkflint",
            "banip",
            "managed_udp",
            if udp { "1" } else { "0" },
        );
    }
    if !banip.saved(&batch).await {
        return;
    }
    if changed && (banip.table_loaded().await || banip.processing()) {
        banip.start(Cmd::new(ACTION).arg("restart"));
    }
}

/// The inside networks in the allowlist, whatever a feed says of them.
async fn sync_networks<R: Runner + 'static>(banip: &Banip<R>, conf: &Conf, bus: &Bus) {
    // netifd not answering (it is being started again) says nothing about
    // them: the interfaces coming up again run this once more
    let Some(dump) = redirect::interfaces(bus).await else {
        return;
    };
    let old = banip.root.read_lossy(ALLOWLIST).unwrap_or_default();
    let before = lists::parse_list(&old);
    let marker = format!("{MANAGED}inside network ");
    // nor does a network that isn't up yet, a moment later: its line stays
    let zones = Banip::<R>::inside_zones(conf.pkg("firewall"));
    let not_up = |name: &str| {
        zones.get(name).is_some_and(|(_, inside)| *inside)
            && dump.iter().any(|i| {
                i.get("interface").and_then(Value::as_str) == Some(name) && !uc::truthy(i.get("up"))
            })
    };
    let mut lines: Vec<String> = before
        .iter()
        .filter(|e| {
            let comment = e.comment.as_deref().unwrap_or_default();
            e.kind == Kind::Comment || comment.strip_prefix(&marker).is_none_or(not_up)
        })
        .map(|e| e.text.clone())
        .collect();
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
        banip.sync_custom();
        return 0;
    }
    if !banip.installed() {
        return 0;
    }
    // one that can't be read doesn't say that banIP is off, or a network gone
    let configs = ["banip", "milkflint", "network", "firewall"];
    if uci::unreadable(&banip.root, &configs).is_some() {
        return 1;
    }
    let conf = Conf::load(&banip.root, &configs);
    let enabled = conf.text("banip", "global", "ban_enabled").as_deref() == Some("1");
    let wanted = enabled && conf.mode() != "ap";
    if what == "all" {
        sync_service(banip, wanted).await;
        sync_crontab(banip, &conf, wanted).await;
        if wanted {
            sync_allowflag(banip, &conf).await;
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
    block_on(async move {
        let bus = Bus::start(Vec::new());
        let code = run_with(&Banip::new(Host::system()), &bus, &what).await;
        bus.stop();
        code
    })
    .unwrap_or(1)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use milkflint_sys::{FakeClock, FakeRunner, Output, Root};
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
    use serde_json::json;

    use super::*;
    use crate::tests::{Doing, netifd};

    /// A router with banIP on, `network` for its interfaces.
    fn router(network: &str, banip: &str, milkflint: &str) -> (tempfile::TempDir, Root) {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for (path, text) in [
            (super::super::SERVICE, "#!/bin/sh\n"),
            (INIT, "#!/bin/sh\n"),
            (
                "/etc/config/banip",
                &format!("config banip 'global'\n\toption ban_enabled '1'\n{banip}"),
            ),
            (
                "/etc/config/milkflint",
                &format!("config banip 'banip'\n\toption schedule 'never'\n{milkflint}"),
            ),
            ("/etc/config/network", network),
            (
                "/etc/config/firewall",
                "config zone\n\toption name 'lan'\n\tlist network 'lan'\n",
            ),
        ] {
            let at = root.path(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, text).unwrap();
            std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        (dir, root)
    }

    fn banip<R: Runner + 'static>(root: &Root, runner: R) -> Banip<R> {
        Banip::new(Host::new(
            root.clone(),
            runner,
            FakeClock::new(1_800_000_000),
        ))
    }

    /// A bus with netifd on it, or without (`network restart`).
    async fn bus(there: bool) -> (FakeUbusd, Bus, Bus) {
        let fake = FakeUbusd::start().unwrap();
        let objects = if there { vec![netifd()] } else { Vec::new() };
        let system = Bus::start_at(fake.path(), objects);
        system.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        (fake, system, client)
    }

    fn ran(banip: &Banip<FakeRunner>) -> Vec<String> {
        banip.runner.seen().iter().map(Cmd::display).collect()
    }

    /// The home's own networks are allowed whatever a feed says of them (a
    /// bogon list has them all). A network that is being restarted doesn't
    /// take them away.
    #[tokio::test]
    async fn the_inside_networks_stay_allowed_while_netifd_does_not_answer() {
        let (_dir, root) = router("", "", "");
        let banip = banip(&root, FakeRunner::new());
        root.mkdir_all("/etc/banip");
        root.write_atomic(ALLOWLIST, b"1.2.3.4\n", 0o644).unwrap();
        let (_fake, _netifd, up) = bus(true).await;
        assert_eq!(run_with(&banip, &up, "networks").await, 0);
        let with = root.read_or_empty(ALLOWLIST);
        assert!(with.starts_with("1.2.3.4\n192.168.1.0/24 "), "{with}");
        assert!(with.ends_with("inside network lan\n"), "{with}");
        let (_fake2, _nothing, away) = bus(false).await;
        assert_eq!(run_with(&banip, &away, "networks").await, 0);
        assert_eq!(root.read_or_empty(ALLOWLIST), with);
        // it answers again, but the network isn't up yet
        let fake = FakeUbusd::start().unwrap();
        let down = json!({ "interface": [ { "interface": "lan", "up": false } ] });
        let netifd =
            Object::new("network.interface").method("dump", NO_ARGS, move |_: Call, (): ()| {
                std::future::ready(Ok::<Value, HandlerError>(down.clone()))
            });
        let system = Bus::start_at(fake.path(), vec![netifd]);
        system.connected(Duration::from_secs(5)).await.unwrap();
        assert_eq!(run_with(&banip, &system, "networks").await, 0);
        assert_eq!(root.read_or_empty(ALLOWLIST), with);
        // one that has left the inside zones goes, up or not
        root.write_atomic("/etc/config/firewall", b"", 0o644)
            .unwrap();
        assert_eq!(run_with(&banip, &system, "networks").await, 0);
        assert_eq!(root.read_or_empty(ALLOWLIST), "1.2.3.4\n");
    }

    /// The ports MilkFlint opened for its VPN servers are remembered as its
    /// own in the same save: were the second of two to fail, they would
    /// count as the user's for ever and stay open once the VPN is gone.
    #[tokio::test]
    async fn the_vpns_ports_and_whose_they_are_are_saved_as_one() {
        let vpn =
            "config interface 'wg'\n\toption proto 'wireguard'\n\toption listen_port '51820'\n";
        let (_dir, root) = router(vpn, "\toption ban_allowflag 'tcp 80'\n", "");
        let saves = FakeRunner::new().answer("/sbin/uci batch", Output::ok(""));
        let banip = banip(&root, saves);
        let conf = Conf::load(&root, &["banip", "milkflint", "network"]);
        sync_allowflag(&banip, &conf).await;
        let seen = banip.runner.seen();
        let batches: Vec<String> = seen
            .iter()
            .filter(|c| c.display() == "/sbin/uci batch")
            .map(Cmd::stdin_text)
            .collect();
        assert_eq!(
            batches,
            [concat!(
                "set banip.global.ban_allowflag='tcp udp 80 51820'\n",
                "add_list milkflint.banip.managed_ports='51820'\n",
                "set milkflint.banip.managed_udp='1'\n",
                "commit banip\n",
                "commit milkflint\n",
            )]
        );
    }

    /// The server's port was open already, by the user's own hand: only
    /// `udp` is added, and there are no ports of MilkFlint's to take away,
    /// which `uci` would call an error. banIP takes it at once.
    #[tokio::test]
    async fn a_vpns_port_that_was_open_already() {
        let vpn =
            "config interface 'wg'\n\toption proto 'wireguard'\n\toption listen_port '51820'\n";
        let (_dir, root) = router(vpn, "\toption ban_allowflag 'tcp 51820'\n", "");
        let loaded = FakeRunner::new().answer(NFT, Output::ok("table inet banIP"));
        let banip = banip(&root, Doing::new(loaded).saving(&root));
        let conf = Conf::load(&root, &["banip", "milkflint", "network"]);
        sync_allowflag(&banip, &conf).await;
        let saved = Conf::load(&root, &["banip", "milkflint"]);
        let flags = saved.list("banip", "global", "ban_allowflag");
        assert_eq!(flags, ["tcp", "udp", "51820"]);
        let udp = saved.text("milkflint", "banip", "managed_udp");
        assert_eq!(udp.as_deref(), Some("1"));
        let ran: Vec<String> = banip.runner.fake.seen().iter().map(Cmd::display).collect();
        assert!(ran.contains(&format!("{ACTION} restart")), "{ran:?}");
    }

    /// Not saved: a restart would load the old ports, for nothing.
    #[tokio::test]
    async fn ports_that_are_not_saved_restart_nothing() {
        let vpn =
            "config interface 'wg'\n\toption proto 'wireguard'\n\toption listen_port '51820'\n";
        let (_dir, root) = router(vpn, "", "");
        let runner = FakeRunner::new()
            .answer(NFT, Output::ok("table inet banIP"))
            .answer(NFT, Output::ok("table inet banIP"));
        let banip = banip(&root, runner);
        let conf = Conf::load(&root, &["banip", "milkflint", "network"]);
        sync_allowflag(&banip, &conf).await;
        let started = format!("{ACTION} restart");
        assert!(!ran(&banip).contains(&started), "{:?}", ran(&banip));
    }

    const LOADED: &str = "/usr/sbin/nft -t list chain inet banIP _reject";
    const ON_BOOT: &str = "/etc/init.d/banip enabled";

    /// banIP's own init brought in line: what's done depends on whether it
    /// starts at boot, runs, and has its rules loaded.
    #[tokio::test]
    async fn banip_is_started_and_stopped_as_the_settings_want() {
        let (_dir, root) = router("", "", "");
        let yes = || Output::ok("");
        for (wanted, runner, did) in [
            // never on before: at boot from now on, and now
            (
                true,
                FakeRunner::new(),
                vec![
                    "/etc/init.d/banip enable",
                    "/usr/libexec/milkflint/banip-action start",
                ],
            ),
            // its loader is at it
            (
                true,
                FakeRunner::new()
                    .answer(ON_BOOT, yes())
                    .answer("/etc/init.d/banip running banip-service", yes()),
                vec![],
            ),
            (
                true,
                FakeRunner::new()
                    .answer(ON_BOOT, yes())
                    .answer(LOADED, yes()),
                vec![],
            ),
            (
                false,
                FakeRunner::new()
                    .answer(ON_BOOT, yes())
                    .answer(LOADED, yes()),
                vec![
                    "/etc/init.d/banip disable",
                    "/etc/init.d/banip stop",
                    "/usr/sbin/nft delete table inet banIP",
                ],
            ),
            (false, FakeRunner::new(), vec![]),
        ] {
            let banip = banip(&root, runner);
            sync_service(&banip, wanted).await;
            let asks = [ON_BOOT, LOADED, "/etc/init.d/banip running"];
            let changes: Vec<String> = ran(&banip)
                .into_iter()
                .filter(|c| !asks.iter().any(|a| c.starts_with(a)))
                .collect();
            assert_eq!(changes, did, "wanted {wanted}");
        }
    }

    /// The whole round, as the init makes it: on, then off.
    #[tokio::test]
    async fn everything_around_banip_follows_the_settings() {
        let (_dir, root) = router("", "", "\toption time '05:30'\n");
        let config = root.read_or_empty("/etc/config/milkflint");
        let weekly = config.replace("'never'", "'weekly'\n\toption day '3'");
        root.write_atomic("/etc/config/milkflint", weekly.as_bytes(), 0o644)
            .unwrap();
        root.mkdir_all("/etc/banip");
        let (_fake, _netifd, bus) = bus(true).await;
        let on = banip(&root, FakeRunner::new());
        assert_eq!(run_with(&on, &bus, "all").await, 0);
        let schedule = "30 5 * * 3 /usr/libexec/milkflint/banip-action reload\n";
        assert!(root.read_or_empty(crontab::CRONTAB).contains(schedule));
        assert!(root.read_or_empty(ALLOWLIST).contains("192.168.1.0/24"));

        // an access point blocks nothing
        let ap = format!("{weekly}\nconfig mode 'mode'\n\toption mode 'ap'\n");
        root.write_atomic("/etc/config/milkflint", ap.as_bytes(), 0o644)
            .unwrap();
        root.remove(ALLOWLIST);
        let off = banip(&root, FakeRunner::new());
        assert_eq!(run_with(&off, &bus, "all").await, 0);
        assert_eq!(root.read_or_empty(crontab::CRONTAB), "");
        assert!(!root.exists(ALLOWLIST));

        // banIP is gone
        root.remove(INIT);
        let gone = banip(&root, FakeRunner::new());
        assert_eq!(run_with(&gone, &bus, "all").await, 0);
        assert_eq!(ran(&gone), Vec::<String>::new());
    }

    #[tokio::test]
    async fn settings_that_cannot_be_read_change_nothing() {
        for config in ["banip", "milkflint", "network", "firewall"] {
            let (_dir, root) = router("", "", "");
            root.mkdir_all("/etc/banip");
            root.write_atomic(ALLOWLIST, b"1.2.3.4\n", 0o644).unwrap();
            let path = format!("/etc/config/{config}");
            let half = format!("{}config 'half\n", root.read_or_empty(&path));
            root.write_atomic(&path, half.as_bytes(), 0o644).unwrap();
            let (_fake, _netifd, bus) = bus(true).await;
            let banip = banip(&root, FakeRunner::new());
            assert_eq!(run_with(&banip, &bus, "all").await, 1, "{config}");
            assert_eq!(ran(&banip), Vec::<String>::new(), "{config}");
            assert_eq!(root.read_or_empty(ALLOWLIST), "1.2.3.4\n", "{config}");
        }
    }

    /// The VPN servers' ports closed again once they're gone, yours kept.
    #[tokio::test]
    async fn the_vpns_ports_go_with_the_vpn_and_yours_stay() {
        for (flags, managed, text) in [
            (
                "udp 51820",
                "\tlist managed_ports '51820'\n\toption managed_udp '1'\n",
                concat!(
                    "delete banip.global.ban_allowflag\n",
                    "delete milkflint.banip.managed_ports\n",
                    "set milkflint.banip.managed_udp='0'\n",
                    "commit banip\ncommit milkflint\n",
                ),
            ),
            (
                "tcp 22 51820",
                "\tlist managed_ports '51820'\n",
                concat!(
                    "set banip.global.ban_allowflag='tcp 22'\n",
                    "delete milkflint.banip.managed_ports\n",
                    "set milkflint.banip.managed_udp='0'\n",
                    "commit banip\ncommit milkflint\n",
                ),
            ),
        ] {
            let flags = format!("\toption ban_allowflag '{flags}'\n");
            let (_dir, root) = router("", &flags, managed);
            let runner = FakeRunner::new()
                .answer("/sbin/uci batch", Output::ok(""))
                .answer(LOADED, Output::ok(""));
            let banip = banip(&root, runner);
            let conf = Conf::load(&root, &["banip", "milkflint", "network"]);
            sync_allowflag(&banip, &conf).await;
            assert_eq!(banip.runner.seen()[0].stdin_text(), text);
            assert_eq!(
                ran(&banip)[2],
                "/usr/libexec/milkflint/banip-action restart"
            );
        }
        // MilkFlint has no settings of its own for banIP yet
        let vpn =
            "config interface 'wg'\n\toption proto 'wireguard'\n\toption listen_port '51820'\n";
        let (_dir, root) = router(vpn, "\toption ban_allowflag 'udp'\n", "");
        root.write_atomic("/etc/config/milkflint", b"", 0o644)
            .unwrap();
        let banip = banip(&root, FakeRunner::new());
        let conf = Conf::load(&root, &["banip", "milkflint", "network"]);
        sync_allowflag(&banip, &conf).await;
        assert_eq!(
            banip.runner.seen()[0].stdin_text(),
            concat!(
                "set banip.global.ban_allowflag='udp 51820'\n",
                "set milkflint.banip=banip\n",
                "add_list milkflint.banip.managed_ports='51820'\n",
                "set milkflint.banip.managed_udp='0'\n",
                "commit banip\ncommit milkflint\n",
            )
        );
    }

    /// The file is what counts: not written, the loaded sets stay too. And a
    /// firewall that refuses a network says so, the file kept.
    #[tokio::test]
    async fn inside_networks_that_cannot_be_saved_or_loaded() {
        let (_dir, root) = router("", "", "");
        let (_fake, _netifd, bus) = bus(true).await;
        crate::tests::full_flash(&root, ALLOWLIST);
        let full = banip(&root, FakeRunner::new());
        assert_eq!(run_with(&full, &bus, "networks").await, 0);
        assert!(!root.exists(ALLOWLIST));
        assert_eq!(ran(&full), Vec::<String>::new());

        let (_dir2, other) = router("", "", "");
        other.mkdir_all("/etc/banip");
        let sets = r#"{ "nftables": [ { "set": { "name": "allowlist.v4", "table": "banIP" } } ] }"#;
        let runner = FakeRunner::new()
            .answer(LOADED, Output::ok(""))
            .answer("/usr/sbin/nft -tj list sets", Output::ok(sets));
        let refused = banip(&other, runner);
        assert_eq!(run_with(&refused, &bus, "networks").await, 0);
        assert!(other.read_or_empty(ALLOWLIST).starts_with("192.168.1.0/24"));
        // the whole of it, then a line at a time
        let batches = ran(&refused)
            .iter()
            .filter(|c| *c == "/usr/sbin/nft -f -")
            .count();
        assert_eq!(batches, 2);
    }

    /// A second round changes nothing, and a note of yours that reads like
    /// a managed line is left; one whose network is gone goes.
    #[tokio::test]
    async fn the_inside_networks_once_they_are_there() {
        let (_dir, root) = router("", "", "");
        let config = root
            .read_or_empty("/etc/config/milkflint")
            .replace("\toption schedule 'never'\n", "");
        root.write_atomic("/etc/config/milkflint", config.as_bytes(), 0o644)
            .unwrap();
        root.mkdir_all("/etc/banip");
        let note = "# milkflint: inside network of mine\n";
        let old = "10.1.0.0/16 # milkflint: inside network old\n";
        root.write_atomic(ALLOWLIST, format!("{note}{old}").as_bytes(), 0o644)
            .unwrap();
        let (_fake, _netifd, up) = bus(true).await;
        let net = format!(
            "192.168.1.0/24{}# milkflint: inside network lan\n",
            " ".repeat(31)
        );
        for round in 0..2 {
            let banip = banip(&root, FakeRunner::new());
            assert_eq!(run_with(&banip, &up, "all").await, 0);
            assert_eq!(root.read_or_empty(ALLOWLIST), format!("{note}{net}"));
            let asked = ran(&banip).iter().filter(|c| *c == LOADED).count();
            assert_eq!(asked, if round == 0 { 2 } else { 1 }, "the loaded sets");
        }
        // no schedule was ever chosen: every day at four
        assert!(
            root.read_or_empty(crontab::CRONTAB)
                .contains("0 4 * * * /usr/libexec")
        );
        // no network of the home's: the line goes, and the file with it
        root.write_atomic("/etc/config/firewall", b"", 0o644)
            .unwrap();
        root.write_atomic(ALLOWLIST, net.as_bytes(), 0o644).unwrap();
        assert_eq!(
            run_with(&banip(&root, FakeRunner::new()), &up, "networks").await,
            0
        );
        assert_eq!(root.read_or_empty(ALLOWLIST), "");
    }

    /// Two tunnels on one port, one that is off, and a port you opened
    /// yourself: each is opened once, and yours isn't MilkFlint's to close.
    #[tokio::test]
    async fn each_vpns_port_once() {
        let wg = |name: &str, port: &str, more: &str| {
            format!(
                "config interface '{name}'\n\toption proto 'wireguard'\n\toption listen_port '{port}'\n{more}"
            )
        };
        let network = [
            wg("a", "51820", ""),
            wg("b", "51820", ""),
            wg("c", "51821", ""),
            wg("d", "51822", "\toption disabled '1'\n"),
            wg("e", "70000", ""),
        ]
        .concat();
        let (_dir, root) = router(&network, "\toption ban_allowflag 'udp 51821'\n", "");
        let banip = banip(&root, FakeRunner::new());
        let conf = Conf::load(&root, &["banip", "milkflint", "network"]);
        sync_allowflag(&banip, &conf).await;
        assert_eq!(
            banip.runner.seen()[0].stdin_text(),
            concat!(
                "set banip.global.ban_allowflag='udp 51821 51820'\n",
                "add_list milkflint.banip.managed_ports='51820'\n",
                "set milkflint.banip.managed_udp='0'\n",
                "commit banip\ncommit milkflint\n",
            )
        );
    }
}
