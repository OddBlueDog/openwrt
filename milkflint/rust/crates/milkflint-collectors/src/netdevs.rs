//! An access point's network devices. hostapd puts a device that joined with
//! an extra password on its VLAN's own netdev (`phy1-ap0-net1` beside
//! `phy1-ap0`), and only that netdev's station dump lists it. Its debugfs
//! station directory and hostapd's client list stay with the access point.

use milkflint_sys::Root;

/// `dev` and its VLANs' netdevs. Another access point whose name starts the
/// same (`wlan0-1` beside `wlan0`), and that sibling's own dynamic VLANs
/// (`wlan0-1-net1`), aren't included: hostapd has a control socket for each
/// access point, and none for a VLAN.
pub(crate) fn with_vlans(root: &Root, dev: &str) -> Vec<String> {
    let prefix = format!("{dev}-");
    let other_aps: Vec<String> = root
        .list("/var/run/hostapd")
        .into_iter()
        .filter(|ap| ap.starts_with(&prefix))
        .collect();
    let vlans = root.list("/sys/class/net").into_iter().filter(|name| {
        name.starts_with(&prefix)
            && root.exists(format!("/sys/class/net/{name}/phy80211"))
            && !root.exists(format!("/var/run/hostapd/{name}"))
            && !other_aps.iter().any(|ap| {
                name == ap
                    || name
                        .strip_prefix(ap.as_str())
                        .is_some_and(|rest| rest.starts_with('-'))
            })
    });
    std::iter::once(dev.to_owned()).chain(vlans).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_access_point_and_its_vlans() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for name in [
            "phy1-ap0",
            "phy1-ap0-net2",
            "phy1-ap0-net1",
            "phy1-ap1",
            "phy1-ap10-net1",
        ] {
            std::fs::create_dir_all(dir.path().join(format!("sys/class/net/{name}/phy80211")))
                .unwrap();
        }
        // not a Wi-Fi netdev
        std::fs::create_dir_all(dir.path().join("sys/class/net/phy1-ap0-br")).unwrap();
        assert_eq!(
            with_vlans(&root, "phy1-ap0"),
            ["phy1-ap0", "phy1-ap0-net1", "phy1-ap0-net2"]
        );
        assert_eq!(with_vlans(&root, "phy0-ap0"), ["phy0-ap0"]);
    }

    #[test]
    fn another_access_point_named_like_a_vlan() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["wlan0", "wlan0-1", "wlan0-net1", "wlan0-1-net1"] {
            std::fs::create_dir_all(dir.path().join(format!("sys/class/net/{name}/phy80211")))
                .unwrap();
        }
        let sockets = dir.path().join("var/run/hostapd");
        std::fs::create_dir_all(&sockets).unwrap();
        for ap in ["wlan0", "wlan0-1"] {
            std::fs::write(sockets.join(ap), "").unwrap();
        }
        let root = Root::at(dir.path());
        assert_eq!(with_vlans(&root, "wlan0-1"), ["wlan0-1", "wlan0-1-net1"]);
        assert_eq!(with_vlans(&root, "wlan0"), ["wlan0", "wlan0-net1"]);
    }
}
