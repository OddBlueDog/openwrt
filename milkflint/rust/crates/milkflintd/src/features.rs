//! The features this build serves over ubus, each in its own process
//! (`milkflintd serve <name>`). A feature listed in [`ALL`] has moved over
//! from its rpcd ucode plugin: the package no longer installs that plugin,
//! and `/etc/init.d/milkflintd` starts one procd instance per name here.

use milkflint_ubus::Object;

/// A feature: its name (as in `package/milkflint/milkflint-ui/files/features/`)
/// and the objects it serves.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Feature {
    pub(crate) name: &'static str,
    pub(crate) objects: fn() -> Vec<Object>,
}

/// Served by `/etc/init.d/milkflintd`.
pub(crate) const ALL: &[Feature] = &[
    Feature {
        name: "adguardhome",
        objects: milkflint_security::adguardhome::objects,
    },
    Feature {
        name: "admin-password",
        objects: milkflint_system::maintenance::admin_password,
    },
    Feature {
        name: "airtime",
        objects: milkflint_collectors::airtime::objects,
    },
    Feature {
        name: "backup-reset",
        objects: milkflint_system::maintenance::backup_reset,
    },
    Feature {
        name: "connections",
        objects: milkflint_network::connections::objects,
    },
    Feature {
        name: "banip",
        objects: milkflint_security::banip::objects,
    },
    Feature {
        name: "core",
        objects: milkflint_network::core_stats::objects,
    },
    Feature {
        name: "dashboard",
        objects: milkflint_system::dashboard::objects,
    },
    Feature {
        name: "data-statistics",
        objects: milkflint_collectors::data_statistics::objects,
    },
    Feature {
        name: "ddns",
        objects: milkflint_network::ddns::objects,
    },
    Feature {
        name: "dnsfilter",
        objects: milkflint_security::dnsfilter::objects,
    },
    Feature {
        name: "device-control",
        objects: milkflint_security::device_control::objects,
    },
    Feature {
        name: "devices-seen",
        objects: milkflint_collectors::devices_seen::objects,
    },
    Feature {
        name: "diagnostics",
        objects: milkflint_network::diagnostics::objects,
    },
    Feature {
        name: "dns",
        objects: milkflint_security::dns::objects,
    },
    Feature {
        name: "https",
        objects: milkflint_security::https::objects,
    },
    Feature {
        name: "language",
        objects: milkflint_system::language::objects,
    },
    Feature {
        name: "logs",
        objects: milkflint_collectors::logs::objects,
    },
    Feature {
        name: "mesh",
        objects: milkflint_wireless::mesh::objects,
    },
    Feature {
        name: "mode",
        objects: milkflint_network::mode::objects,
    },
    Feature {
        name: "network-quality",
        objects: milkflint_collectors::network_quality::objects,
    },
    Feature {
        name: "openvpn",
        objects: milkflint_network::openvpn::objects,
    },
    Feature {
        name: "pkg-update",
        objects: milkflint_system::pkg_update::objects,
    },
    Feature {
        name: "processes",
        objects: milkflint_network::processes::objects,
    },
    Feature {
        name: "radar-scan",
        objects: milkflint_wireless::radar::objects,
    },
    Feature {
        name: "storage",
        objects: milkflint_system::storage::objects,
    },
    Feature {
        name: "tailscale",
        objects: milkflint_network::tailscale::objects,
    },
    Feature {
        name: "test-bench",
        objects: milkflint_bench::objects,
    },
    Feature {
        name: "themes",
        objects: milkflint_system::themes::objects,
    },
    Feature {
        name: "tuning",
        objects: milkflint_network::tuning::objects,
    },
    Feature {
        name: "upgrade",
        objects: milkflint_system::upgrade::objects,
    },
    Feature {
        name: "upnp",
        objects: milkflint_network::upnp::objects,
    },
    Feature {
        name: "vpn",
        objects: milkflint_network::vpn::objects,
    },
    Feature {
        name: "usb-internet",
        objects: milkflint_system::usb_internet::objects,
    },
    Feature {
        name: "wifi-scan",
        objects: milkflint_wireless::scan::objects,
    },
    Feature {
        name: "wifi",
        objects: milkflint_wireless::wifi::objects,
    },
    Feature {
        name: "wifi-roaming",
        objects: milkflint_wireless::roaming::objects,
    },
];

/// Served by a daemon of their own, only on a router that has what they're
/// for: here for the schema.
#[cfg(feature = "schema")]
pub(crate) const ON_DEMAND: &[Feature] = &[
    Feature {
        name: "autorate",
        objects: milkflint_network::autorate::objects,
    },
    Feature {
        name: "ups",
        objects: milkflint_system::ups::objects,
    },
];

/// Run only by hand: a test object for the ubus layer itself.
const DEV: &[Feature] = &[Feature {
    name: "selftest",
    objects: crate::selftest::objects,
}];

/// A feature by name.
pub(crate) fn find(name: &str) -> Option<&'static Feature> {
    ALL.iter().chain(DEV).find(|f| f.name == name)
}
