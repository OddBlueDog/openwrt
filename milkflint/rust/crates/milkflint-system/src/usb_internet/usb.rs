//! What's on the USB port, as sysfs shows it by the kernel driver that took it.

use milkflint_sys::Root;

const MISC: &str = "/sys/class/usbmisc";
const NET: &str = "/sys/class/net";
const DEVICES: &str = "/sys/bus/usb/devices";

/// The kind of thing that can carry the internet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A modem spoken to with `uqmi`.
    Qmi,
    /// A modem spoken to with `umbim`.
    Mbim,
    /// A network device over USB: Android's tethering, or a dongle that
    /// routes by itself.
    Phone,
    Iphone,
}

impl Kind {
    pub const fn is_modem(self) -> bool {
        matches!(self, Self::Qmi | Self::Mbim)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub kind: Kind,
    /// A modem's control device (`/dev/cdc-wdm0`), or a phone's network
    /// device (`usb0`).
    pub device: String,
    /// Its own name for itself, or empty.
    pub name: String,
}

fn driver(root: &Root, class: &str) -> Option<String> {
    let target = root.link_target(format!("{class}/device/driver"))?;
    Some(target.file_name()?.to_string_lossy().into_owned())
}

fn product(root: &Root, class: &str) -> String {
    // the class device's parent is one of the USB device's interfaces
    root.read_line(format!("{class}/device/../product"))
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

fn look(root: &Root, dir: &str, kind_of: fn(&str) -> Option<Kind>) -> Option<Found> {
    root.list(dir).into_iter().find_map(|node| {
        let class = format!("{dir}/{node}");
        let kind = kind_of(&driver(root, &class)?)?;
        let name = product(root, &class);
        let device = if kind.is_modem() {
            format!("/dev/{node}")
        } else {
            node
        };
        Some(Found { kind, device, name })
    })
}

/// The first modem, or else the first phone.
pub fn find(root: &Root) -> Option<Found> {
    look(root, MISC, |driver| match driver {
        "qmi_wwan" => Some(Kind::Qmi),
        "cdc_mbim" => Some(Kind::Mbim),
        _ => None,
    })
    .or_else(|| {
        look(root, NET, |driver| match driver {
            "rndis_host" | "cdc_ether" | "cdc_ncm" => Some(Kind::Phone),
            "ipheth" => Some(Kind::Iphone),
            _ => None,
        })
    })
}

/// Whether a second device shares the port, through a hub: a drive, a UPS.
pub fn shared(root: &Root) -> bool {
    root.list(DEVICES)
        .into_iter()
        // devices are `1-1` or `1-1.2`; `usb1` is the port itself, `1-1:1.0`
        // an interface
        .filter(|n| n.contains('-') && !n.contains(':'))
        // class 09 is a hub
        .filter(|n| {
            root.read_line(format!("{DEVICES}/{n}/bDeviceClass"))
                .as_deref()
                != Some("09")
        })
        .nth(1)
        .is_some()
}
