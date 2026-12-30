//! MilkFlint's always-on recorders: each a long-running tool of its own
//! (`/usr/libexec/milkflint/<name>`, a procd service of its feature), so a
//! recorder that fails stops alone and procd starts it again; and the
//! objects their pages read.

#![forbid(unsafe_code)]

pub mod airtime;
mod append;
pub mod data_statistics;
pub mod devices_seen;
pub mod logs;
mod netdevs;
pub mod network_quality;
pub mod sensors;
mod told;
pub mod ucode;

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;
    use milkflint_sys::Root;
    use std::time::Duration;

    #[test]
    fn the_objects_the_pages_call() {
        let objects = [
            airtime::objects(),
            data_statistics::objects(),
            devices_seen::objects(),
            logs::objects(),
            network_quality::objects(),
        ];
        let names: Vec<String> = objects
            .iter()
            .flatten()
            .map(|o| o.name().to_owned())
            .collect();
        assert_eq!(
            names,
            [
                "milkflint.airtime",
                "milkflint.traffic",
                "milkflint.devices",
                "milkflint.logs",
                "milkflint.netquality",
            ]
        );
    }

    /// `run` until there's a `file`.
    async fn until(run: impl Future<Output = ()>, file: &str) {
        let made = async {
            while !Root::system().exists(file) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            () = run => assert!(false, "{file}: it ended"),
            r = tokio::time::timeout(Duration::from_secs(20), made) => r.unwrap(),
        }
    }

    /// The recorders on a system with nothing of a router's: no ubusd, no
    /// Wi-Fi, no gateway, none of its programs.
    #[tokio::test]
    async fn the_recorders_start_anywhere() {
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        let bus = milkflint_ubus::Bus::start_at("/none", Vec::new());
        airtime::run(&bus, std::future::ready(())).await;
        assert!(Root::system().exists(airtime::service::STATE));
        let sensors = Box::pin(sensors::run(&bus));
        until(sensors, sensors::service::STATE).await;
        let probe = Box::pin(network_quality::run());
        until(probe, network_quality::probe::STATE).await;
        // (off without the page's settings: no history)
        let usage = tokio::time::timeout(Duration::from_millis(200), data_statistics::run());
        assert!(usage.await.is_err());
        assert!(!Root::system().exists(data_statistics::sampler::STATE));
        // logd isn't there: procd starts it again
        assert_eq!(logs::keeper(bus, &["wifi=1".to_owned()]).await, 1);
        assert!(Root::system().exists("/tmp/milkflint-logs/wifi.log"));
    }
}
