//! nl80211, the kernel's Wi-Fi configuration over generic netlink: the
//! requests MilkFlint's features make, without libnl and without `unsafe`
//! (rustix's netlink socket).
//!
//! Replies are read into structs whose fields are the attributes as ucode's
//! `nl80211` module names them (`signal_avg`, `tx_duration`,
//! `chain_signal_avg`, ...), each `None` where the kernel sent none (ucode's
//! `null`), with the module's types: `s8` signals, `u16`/`u32`/`u64`
//! counters, flags as `bool`. Checked against ucode-mod-nl80211
//! 2026.01.16 on the QEMU VM's `mac80211_hwsim` radios (kernel 6.12).
//!
//! The codec (building requests, reading replies) is plain code that tests
//! run on any host; the socket is Linux's ([`Nl80211`] fails with
//! `Unsupported` elsewhere).

use std::io;

/// nl80211's commands (`enum nl80211_commands`).
mod cmd {
    pub(super) const SET_WIPHY: u8 = 2;
    pub(super) const GET_INTERFACE: u8 = 5;
    pub(super) const NEW_INTERFACE: u8 = 7;
    pub(super) const DEL_INTERFACE: u8 = 8;
    pub(super) const GET_SCAN: u8 = 32;
    pub(super) const TRIGGER_SCAN: u8 = 33;
    pub(super) const NEW_SCAN_RESULTS: u8 = 34;
    pub(super) const SCAN_ABORTED: u8 = 35;
    pub(super) const GET_STATION: u8 = 17;
    pub(super) const SET_STATION: u8 = 18;
    pub(super) const GET_SURVEY: u8 = 50;
}

/// nl80211's attributes (`enum nl80211_attrs`).
mod attr {
    pub(super) const WIPHY: u16 = 1;
    pub(super) const IFINDEX: u16 = 3;
    pub(super) const IFNAME: u16 = 4;
    pub(super) const IFTYPE: u16 = 5;
    pub(super) const MAC: u16 = 6;
    pub(super) const WIPHY_FREQ: u16 = 38;
    pub(super) const SSID: u16 = 52;
    pub(super) const SCAN_SSIDS: u16 = 45;
    pub(super) const BSS: u16 = 47;
    pub(super) const SCAN_FLAGS: u16 = 158;
    pub(super) const STA_INFO: u16 = 21;
    pub(super) const SURVEY_INFO: u16 = 84;
    pub(super) const CHANNEL_WIDTH: u16 = 159;
    pub(super) const CENTER_FREQ1: u16 = 160;
    pub(super) const AIRTIME_WEIGHT: u16 = 274;
}

/// A station's figures (`enum nl80211_sta_info`).
mod sta {
    pub(super) const INACTIVE_TIME: u16 = 1;
    pub(super) const RX_BYTES: u16 = 2;
    pub(super) const TX_BYTES: u16 = 3;
    pub(super) const SIGNAL: u16 = 7;
    pub(super) const TX_BITRATE: u16 = 8;
    pub(super) const RX_PACKETS: u16 = 9;
    pub(super) const TX_PACKETS: u16 = 10;
    pub(super) const TX_RETRIES: u16 = 11;
    pub(super) const TX_FAILED: u16 = 12;
    pub(super) const SIGNAL_AVG: u16 = 13;
    pub(super) const RX_BITRATE: u16 = 14;
    pub(super) const CONNECTED_TIME: u16 = 16;
    pub(super) const RX_BYTES64: u16 = 23;
    pub(super) const TX_BYTES64: u16 = 24;
    pub(super) const CHAIN_SIGNAL: u16 = 25;
    pub(super) const CHAIN_SIGNAL_AVG: u16 = 26;
    pub(super) const RX_DURATION: u16 = 32;
    pub(super) const TX_DURATION: u16 = 39;
    pub(super) const AIRTIME_WEIGHT: u16 = 40;
}

/// A rate (`enum nl80211_rate_info`).
mod rate {
    pub(super) const BITRATE: u16 = 1;
    pub(super) const MCS: u16 = 2;
    pub(super) const WIDTH_40: u16 = 3;
    pub(super) const BITRATE32: u16 = 5;
    pub(super) const VHT_MCS: u16 = 6;
    pub(super) const VHT_NSS: u16 = 7;
    pub(super) const WIDTH_80: u16 = 8;
    pub(super) const WIDTH_80P80: u16 = 9;
    pub(super) const WIDTH_160: u16 = 10;
    pub(super) const HE_MCS: u16 = 13;
    pub(super) const HE_NSS: u16 = 14;
    pub(super) const WIDTH_320: u16 = 18;
    pub(super) const EHT_MCS: u16 = 19;
    pub(super) const EHT_NSS: u16 = 20;
}

/// A scan result (`enum nl80211_bss`).
mod bss {
    pub(super) const BSSID: u16 = 1;
    pub(super) const FREQUENCY: u16 = 2;
    pub(super) const BEACON_INTERVAL: u16 = 4;
    pub(super) const CAPABILITY: u16 = 5;
    pub(super) const INFORMATION_ELEMENTS: u16 = 6;
    pub(super) const SIGNAL_MBM: u16 = 7;
    pub(super) const SEEN_MS_AGO: u16 = 10;
    pub(super) const BEACON_IES: u16 = 11;
}

/// A channel's survey (`enum nl80211_survey_info`).
mod survey {
    pub(super) const FREQUENCY: u16 = 1;
    pub(super) const NOISE: u16 = 2;
    pub(super) const TIME: u16 = 4;
    pub(super) const TIME_BUSY: u16 = 5;
    pub(super) const TIME_TX: u16 = 8;
}

/// Netlink's own message types and flags.
mod nl {
    pub(super) const NLMSG_NOOP: u16 = 1;
    pub(super) const NLMSG_ERROR: u16 = 2;
    pub(super) const NLMSG_DONE: u16 = 3;
    pub(super) const NLMSG_OVERRUN: u16 = 4;
    pub(super) const F_REQUEST: u16 = 1;
    pub(super) const F_ACK: u16 = 4;
    pub(super) const F_DUMP: u16 = 0x300;
    /// The type bits of an attribute (without `NLA_F_NESTED` and
    /// `NLA_F_NET_BYTEORDER`).
    pub(super) const TYPE_MASK: u16 = 0x3fff;
    pub(super) const HDR: usize = 16;
    pub(super) const GENL_HDR: usize = 4;
    /// generic netlink's controller, and what it's asked
    pub(super) const GENL_ID_CTRL: u16 = 0x10;
    pub(super) const CTRL_CMD_GETFAMILY: u8 = 3;
    pub(super) const CTRL_ATTR_FAMILY_ID: u16 = 1;
    pub(super) const CTRL_ATTR_FAMILY_NAME: u16 = 2;
    pub(super) const CTRL_ATTR_MCAST_GROUPS: u16 = 7;
    pub(super) const CTRL_ATTR_MCAST_GRP_NAME: u16 = 1;
    pub(super) const CTRL_ATTR_MCAST_GRP_ID: u16 = 2;
}

/// `NL80211_IFTYPE_AP`.
pub const IFTYPE_AP: u32 = 3;
/// `NL80211_IFTYPE_AP_VLAN`: an access point's interface for some of its
/// stations (WDS, a per-device VLAN).
pub const IFTYPE_AP_VLAN: u32 = 4;
/// `NL80211_IFTYPE_MONITOR`.
pub const IFTYPE_MONITOR: u32 = 6;
/// `NL80211_SCAN_FLAG_FLUSH`: the radio's cache emptied first.
pub const SCAN_FLAG_FLUSH: u32 = 1 << 1;
/// `NL80211_SCAN_FLAG_AP`: a beaconing access point may scan.
pub const SCAN_FLAG_AP: u32 = 1 << 2;

/// An interface, as `NL80211_CMD_GET_INTERFACE`'s dump lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IfaceInfo {
    /// Its index.
    pub ifindex: Option<u32>,
    /// Its name.
    pub ifname: Option<String>,
    /// `enum nl80211_iftype` ([`IFTYPE_AP`] for an access point).
    pub iftype: Option<u32>,
    /// Its radio's index.
    pub wiphy: Option<u32>,
    /// Its address.
    pub mac: Option<[u8; 6]>,
    /// The primary channel, MHz.
    pub wiphy_freq: Option<u32>,
    /// `enum nl80211_chan_width`.
    pub channel_width: Option<u32>,
    /// The centre of the whole channel, MHz.
    pub center_freq1: Option<u32>,
    /// Its network's name (`NL80211_ATTR_SSID`, an access point's).
    pub ssid: Option<String>,
}

impl IfaceInfo {
    /// Whether its stations are devices that joined it: an access point's
    /// (`AP`, `AP_VLAN`) with a name. A station interface's "station" is
    /// the network it joined (a repeater's or WISP's upstream router).
    pub fn serves_devices(&self) -> bool {
        matches!(self.iftype, Some(IFTYPE_AP | IFTYPE_AP_VLAN))
            && self.ifname.as_ref().is_some_and(|n| !n.is_empty())
    }
}

/// An information element: its id and its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ie {
    /// The element id.
    pub kind: u8,
    /// Its body.
    pub data: Vec<u8>,
}

/// A network a scan heard (`NL80211_ATTR_BSS`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bss {
    /// Its address.
    pub bssid: Option<[u8; 6]>,
    /// Its primary channel, MHz.
    pub frequency: Option<u32>,
    /// Time units between beacons.
    pub beacon_interval: Option<u16>,
    /// The capability field.
    pub capability: Option<u16>,
    /// The signal, 1/100 dBm.
    pub signal_mbm: Option<i32>,
    /// How long ago it was last heard, ms.
    pub seen_ms_ago: Option<i32>,
    /// The elements of its last frame.
    pub information_elements: Option<Vec<Ie>>,
    /// The elements of its last beacon.
    pub beacon_ies: Option<Vec<Ie>>,
}

/// Information elements as ucode's module splits them: whole elements
/// while they fit, the rest dropped; `None` for fewer than two bytes.
pub fn parse_ies(raw: &[u8]) -> Option<Vec<Ie>> {
    if raw.len() < 2 {
        return None;
    }
    let mut out = Vec::new();
    let mut rest = raw;
    while let [kind, len, body @ ..] = rest {
        let n = usize::from(*len);
        let Some(data) = body.get(..n) else { break };
        out.push(Ie {
            kind: *kind,
            data: data.to_vec(),
        });
        rest = body.get(n..).unwrap_or_default();
    }
    Some(out)
}

fn mac_of(p: &[u8]) -> Option<[u8; 6]> {
    p.get(..6)?.try_into().ok()
}

fn i32_of(p: &[u8]) -> Option<i32> {
    Some(i32::from_ne_bytes(p.get(..4)?.try_into().ok()?))
}

/// An interface from a `GET_INTERFACE` dump message's attributes.
pub fn parse_iface_info(attrs: &[u8]) -> IfaceInfo {
    let mut i = IfaceInfo::default();
    for (kind, v) in attributes(attrs) {
        match kind {
            attr::IFINDEX => i.ifindex = u32_of(v),
            attr::IFNAME => {
                let name = v.split(|b| *b == 0).next().unwrap_or_default();
                i.ifname = Some(String::from_utf8_lossy(name).into_owned());
            }
            attr::IFTYPE => i.iftype = u32_of(v),
            attr::WIPHY => i.wiphy = u32_of(v),
            attr::MAC => i.mac = mac_of(v),
            attr::WIPHY_FREQ => i.wiphy_freq = u32_of(v),
            attr::CHANNEL_WIDTH => i.channel_width = u32_of(v),
            attr::CENTER_FREQ1 => i.center_freq1 = u32_of(v),
            attr::SSID => i.ssid = Some(String::from_utf8_lossy(v).into_owned()),
            _ => {}
        }
    }
    i
}

/// A network from a `GET_SCAN` dump message's attributes; `None` without
/// its `NL80211_ATTR_BSS`.
pub fn parse_bss(attrs: &[u8]) -> Option<Bss> {
    let (_, nested) = attributes(attrs).find(|(k, _)| *k == attr::BSS)?;
    let mut b = Bss::default();
    for (kind, v) in attributes(nested) {
        match kind {
            bss::BSSID => b.bssid = mac_of(v),
            bss::FREQUENCY => b.frequency = u32_of(v),
            bss::BEACON_INTERVAL => b.beacon_interval = u16_of(v),
            bss::CAPABILITY => b.capability = u16_of(v),
            bss::SIGNAL_MBM => b.signal_mbm = i32_of(v),
            bss::SEEN_MS_AGO => b.seen_ms_ago = i32_of(v),
            bss::INFORMATION_ELEMENTS => b.information_elements = parse_ies(v),
            bss::BEACON_IES => b.beacon_ies = parse_ies(v),
            _ => {}
        }
    }
    Some(b)
}

/// A scan's end, as the scan group tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanEvent {
    /// `NL80211_CMD_NEW_SCAN_RESULTS` for this radio.
    Done(Option<u32>),
    /// `NL80211_CMD_SCAN_ABORTED` for this radio.
    Aborted(Option<u32>),
}

/// The scan event in one message of the scan group, if it is one.
pub fn parse_scan_event(msg: &[u8]) -> Option<ScanEvent> {
    let command = *msg.get(nl::HDR)?;
    let attrs = msg
        .get(nl::HDR.saturating_add(nl::GENL_HDR)..)
        .unwrap_or_default();
    let wiphy = attributes(attrs)
        .find(|(k, _)| *k == attr::WIPHY)
        .and_then(|(_, v)| u32_of(v));
    match command {
        cmd::NEW_SCAN_RESULTS => Some(ScanEvent::Done(wiphy)),
        cmd::SCAN_ABORTED => Some(ScanEvent::Aborted(wiphy)),
        _ => None,
    }
}

/// A multicast group's id from the controller's reply about the family.
pub fn group_id(attrs: &[u8], name: &str) -> Option<u32> {
    let (_, groups) = attributes(attrs).find(|(k, _)| *k == nl::CTRL_ATTR_MCAST_GROUPS)?;
    attributes(groups).find_map(|(_, group)| {
        let mut id = None;
        let mut found = false;
        for (k, v) in attributes(group) {
            match k {
                nl::CTRL_ATTR_MCAST_GRP_NAME => {
                    found = v.split(|b| *b == 0).next() == Some(name.as_bytes());
                }
                nl::CTRL_ATTR_MCAST_GRP_ID => id = u32_of(v),
                _ => {}
            }
        }
        if found { id } else { None }
    })
}

/// libnl's text for a kernel error (`nl_geterror(nl_syserr2nlerr(errno))`),
/// as ucode's module reports a failed request.
pub const fn libnl_error(errno: i32) -> &'static str {
    match errno {
        9 | 88 => "Bad socket",
        17 | 98 => "Object exists",
        99 => "Invalid address for specified address family",
        2 | 3 => "Object not found",
        4 => "Interrupted system call",
        11 => "Try again",
        14 | 22 | 92 => "Invalid input data or parameter",
        13 => "No Access",
        12 | 105 => "Out of memory",
        97 => "Address family not supported",
        93 => "Protocol mismatch",
        95 => "Operation not supported",
        1 => "Operation not permitted",
        16 => "Object busy",
        34 => "Input data out of range",
        19 => "No such device",
        _ => "Unspecific failure",
    }
}

/// A rate the router sends or receives at (`tx_bitrate`, `rx_bitrate`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RateInfo {
    /// In 100 kbit/s, when it fits 16 bits.
    pub bitrate: Option<u16>,
    /// In 100 kbit/s.
    pub bitrate32: Option<u32>,
    /// 802.11n's MCS (0-31).
    pub mcs: Option<u8>,
    /// 802.11ac's MCS and streams.
    pub vht_mcs: Option<u8>,
    /// 802.11ac's streams.
    pub vht_nss: Option<u8>,
    /// 802.11ax's MCS.
    pub he_mcs: Option<u8>,
    /// 802.11ax's streams.
    pub he_nss: Option<u8>,
    /// 802.11be's MCS.
    pub eht_mcs: Option<u8>,
    /// 802.11be's streams.
    pub eht_nss: Option<u8>,
    /// The width it's sent at, MHz: 20, or 40, 80, 160 (80+80 too) or 320
    /// by the flags ucode's module calls `width_40` ... `width_320`, the
    /// widest of them.
    pub mhz: u16,
}

/// A station (`NL80211_CMD_GET_STATION`'s `sta_info`, and its `mac`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Station {
    /// Its address.
    pub mac: Option<[u8; 6]>,
    /// dBm, the last frame's.
    pub signal: Option<i8>,
    /// dBm, averaged.
    pub signal_avg: Option<i8>,
    /// ms since it was last heard.
    pub inactive_time: Option<u32>,
    /// Packets from it.
    pub rx_packets: Option<u32>,
    /// Bytes received, 32 bits.
    pub rx_bytes: Option<u32>,
    /// Bytes sent, 32 bits.
    pub tx_bytes: Option<u32>,
    /// Bytes received.
    pub rx_bytes64: Option<u64>,
    /// Bytes sent.
    pub tx_bytes64: Option<u64>,
    /// Packets sent.
    pub tx_packets: Option<u32>,
    /// Retries.
    pub tx_retries: Option<u32>,
    /// Frames given up on.
    pub tx_failed: Option<u32>,
    /// How the router sends to it.
    pub tx_bitrate: Option<RateInfo>,
    /// How it sends to the router.
    pub rx_bitrate: Option<RateInfo>,
    /// Seconds since it connected.
    pub connected_time: Option<u32>,
    /// Each antenna's signal, dBm.
    pub chain_signal: Option<Vec<i8>>,
    /// Each antenna's signal, dBm, averaged.
    pub chain_signal_avg: Option<Vec<i8>>,
    /// Microseconds of air its frames to the router took.
    pub rx_duration: Option<u64>,
    /// Microseconds of air the router's frames to it took.
    pub tx_duration: Option<u64>,
    /// Its airtime weight (only where the driver shares the air by weight).
    pub airtime_weight: Option<u16>,
}

/// A channel's counters (`NL80211_CMD_GET_SURVEY`'s `survey_info`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Survey {
    /// MHz.
    pub frequency: Option<u32>,
    /// dBm.
    pub noise: Option<i8>,
    /// ms on the channel.
    pub time: Option<u64>,
    /// ms it was busy.
    pub busy: Option<u64>,
    /// ms the radio sent.
    pub time_tx: Option<u64>,
}

/// An interface's channel (`NL80211_CMD_GET_INTERFACE`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Interface {
    /// `enum nl80211_chan_width`.
    pub channel_width: Option<u32>,
    /// The centre of the whole channel, MHz.
    pub center_freq1: Option<u32>,
}

/// The attributes in `buf`: `(type, payload)`, stopping at the first
/// malformed one (as libnl's `nla_for_each_attr`).
pub fn attributes(buf: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    let mut rest = buf;
    std::iter::from_fn(move || {
        let len = usize::from(u16::from_ne_bytes([*rest.first()?, *rest.get(1)?]));
        let kind = u16::from_ne_bytes([*rest.get(2)?, *rest.get(3)?]) & nl::TYPE_MASK;
        let payload = rest.get(4..len)?;
        rest = rest.get(align4(len)..).unwrap_or_default();
        Some((kind, payload))
    })
}

const fn align4(n: usize) -> usize {
    match n.checked_add(3) {
        Some(m) => m & !3,
        None => usize::MAX,
    }
}

const fn u8_of(p: &[u8]) -> Option<u8> {
    p.first().copied()
}

fn i8_of(p: &[u8]) -> Option<i8> {
    p.first().map(|b| i8::from_ne_bytes([*b]))
}

fn u16_of(p: &[u8]) -> Option<u16> {
    Some(u16::from_ne_bytes(p.get(..2)?.try_into().ok()?))
}

fn u32_of(p: &[u8]) -> Option<u32> {
    Some(u32::from_ne_bytes(p.get(..4)?.try_into().ok()?))
}

fn u64_of(p: &[u8]) -> Option<u64> {
    Some(u64::from_ne_bytes(p.get(..8)?.try_into().ok()?))
}

fn signals(p: &[u8]) -> Vec<i8> {
    attributes(p).filter_map(|(_, v)| i8_of(v)).collect()
}

fn rate_info(p: &[u8]) -> RateInfo {
    let mut r = RateInfo {
        mhz: 20,
        ..RateInfo::default()
    };
    for (kind, v) in attributes(p) {
        match kind {
            rate::BITRATE => r.bitrate = u16_of(v),
            rate::BITRATE32 => r.bitrate32 = u32_of(v),
            rate::MCS => r.mcs = u8_of(v),
            rate::VHT_MCS => r.vht_mcs = u8_of(v),
            rate::VHT_NSS => r.vht_nss = u8_of(v),
            rate::HE_MCS => r.he_mcs = u8_of(v),
            rate::HE_NSS => r.he_nss = u8_of(v),
            rate::EHT_MCS => r.eht_mcs = u8_of(v),
            rate::EHT_NSS => r.eht_nss = u8_of(v),
            rate::WIDTH_40 => r.mhz = r.mhz.max(40),
            rate::WIDTH_80 => r.mhz = r.mhz.max(80),
            rate::WIDTH_80P80 | rate::WIDTH_160 => r.mhz = r.mhz.max(160),
            rate::WIDTH_320 => r.mhz = r.mhz.max(320),
            _ => {}
        }
    }
    r
}

/// A station from a `GET_STATION` reply's attributes (after the generic
/// netlink header).
pub fn parse_station(attrs: &[u8]) -> Station {
    let mut s = Station::default();
    for (kind, v) in attributes(attrs) {
        match kind {
            attr::MAC => s.mac = v.get(..6).and_then(|m| m.try_into().ok()),
            attr::STA_INFO => {
                for (k, i) in attributes(v) {
                    match k {
                        sta::RX_BYTES => s.rx_bytes = u32_of(i),
                        sta::TX_BYTES => s.tx_bytes = u32_of(i),
                        sta::SIGNAL => s.signal = i8_of(i),
                        sta::SIGNAL_AVG => s.signal_avg = i8_of(i),
                        sta::TX_BITRATE => s.tx_bitrate = Some(rate_info(i)),
                        sta::RX_BITRATE => s.rx_bitrate = Some(rate_info(i)),
                        sta::INACTIVE_TIME => s.inactive_time = u32_of(i),
                        sta::RX_PACKETS => s.rx_packets = u32_of(i),
                        sta::TX_PACKETS => s.tx_packets = u32_of(i),
                        sta::TX_RETRIES => s.tx_retries = u32_of(i),
                        sta::TX_FAILED => s.tx_failed = u32_of(i),
                        sta::CONNECTED_TIME => s.connected_time = u32_of(i),
                        sta::RX_BYTES64 => s.rx_bytes64 = u64_of(i),
                        sta::TX_BYTES64 => s.tx_bytes64 = u64_of(i),
                        sta::CHAIN_SIGNAL => s.chain_signal = Some(signals(i)),
                        sta::CHAIN_SIGNAL_AVG => s.chain_signal_avg = Some(signals(i)),
                        sta::RX_DURATION => s.rx_duration = u64_of(i),
                        sta::TX_DURATION => s.tx_duration = u64_of(i),
                        sta::AIRTIME_WEIGHT => s.airtime_weight = u16_of(i),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    s
}

/// A channel from a `GET_SURVEY` reply's attributes; `None` without its
/// `survey_info`.
pub fn parse_survey(attrs: &[u8]) -> Option<Survey> {
    let (_, info) = attributes(attrs).find(|(k, _)| *k == attr::SURVEY_INFO)?;
    let mut s = Survey::default();
    for (kind, v) in attributes(info) {
        match kind {
            survey::FREQUENCY => s.frequency = u32_of(v),
            survey::NOISE => s.noise = i8_of(v),
            survey::TIME => s.time = u64_of(v),
            survey::TIME_BUSY => s.busy = u64_of(v),
            survey::TIME_TX => s.time_tx = u64_of(v),
            _ => {}
        }
    }
    Some(s)
}

/// An interface from a `GET_INTERFACE` reply's attributes.
pub fn parse_interface(attrs: &[u8]) -> Interface {
    let mut i = Interface::default();
    for (kind, v) in attributes(attrs) {
        match kind {
            attr::CHANNEL_WIDTH => i.channel_width = u32_of(v),
            attr::CENTER_FREQ1 => i.center_freq1 = u32_of(v),
            _ => {}
        }
    }
    i
}

/// `aa:bb:cc:dd:ee:ff`, as ucode's module writes an address.
pub fn format_mac(mac: [u8; 6]) -> String {
    milkflint_core::names::format_mac(&mac)
}

/// An address written as six hex bytes with colons (one or two digits
/// each, either case), as `ether_aton` reads it.
pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let mut out = [0_u8; 6];
    let mut parts = text.split(':');
    for slot in &mut out {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 2 || !p.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *slot = u8::from_str_radix(p, 16).ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// Formats an nl80211 I/O error cleanly (stripping Rust's ` (os error N)`
/// suffix) for user-facing scan/radar error messages.
pub fn error_text(e: &io::Error) -> String {
    let s = e.to_string();
    s.find(" (os error ").map_or_else(
        || s.clone(),
        |at| s.get(..at).unwrap_or_default().to_owned(),
    )
}

/// A request to generic netlink family `family`.
///
/// The netlink header, the generic netlink header (version 1), then each
/// attribute. A dump asks for every object (ending with `NLMSG_DONE`),
/// anything else for the kernel's acknowledgement.
pub fn request(family: u16, seq: u32, command: u8, dump: bool, attrs: &[(u16, &[u8])]) -> Vec<u8> {
    let flags = if dump {
        nl::F_REQUEST | nl::F_DUMP
    } else {
        nl::F_REQUEST | nl::F_ACK
    };
    let mut body = Vec::with_capacity(48);
    for (kind, payload) in attrs {
        let len = payload.len().saturating_add(4);
        body.extend_from_slice(&u16::try_from(len).unwrap_or(u16::MAX).to_ne_bytes());
        body.extend_from_slice(&kind.to_ne_bytes());
        body.extend_from_slice(payload);
        body.resize(align4(body.len()), 0);
    }
    let total = body.len().saturating_add(nl::HDR + nl::GENL_HDR);
    let mut m = Vec::with_capacity(total);
    m.extend_from_slice(&u32::try_from(total).unwrap_or(u32::MAX).to_ne_bytes());
    m.extend_from_slice(&family.to_ne_bytes());
    m.extend_from_slice(&flags.to_ne_bytes());
    m.extend_from_slice(&seq.to_ne_bytes());
    // the port: 0, the kernel fills it in
    m.extend_from_slice(&[0; 4]);
    m.extend_from_slice(&[command, 1, 0, 0]);
    m.extend_from_slice(&body);
    m
}

/// What one message of a reply said.
#[derive(Debug, PartialEq, Eq)]
enum Part<'a> {
    /// A message of the family: its attributes.
    Data(&'a [u8]),
    /// The end of a dump, or the acknowledgement of a request.
    Done,
    /// The kernel's error (a positive errno).
    Error(i32),
    /// Another request's, or a no-op.
    Skip,
}

/// The messages in one datagram of replies to request `seq`.
fn parts(buf: &[u8], seq: u32) -> impl Iterator<Item = Part<'_>> {
    let mut rest = buf;
    std::iter::from_fn(move || {
        let len = usize::try_from(u32_of(rest)?).ok()?;
        let msg = rest.get(..len).filter(|_| len >= nl::HDR)?;
        rest = rest.get(align4(len)..).unwrap_or_default();
        let kind = u16_of(msg.get(4..)?)?;
        let their_seq = u32_of(msg.get(8..)?)?;
        let body = msg.get(nl::HDR..).unwrap_or_default();
        if their_seq != seq || kind == nl::NLMSG_NOOP {
            return Some(Part::Skip);
        }
        Some(match kind {
            nl::NLMSG_ERROR | nl::NLMSG_DONE => {
                // DONE may carry the dump's error too
                let code = body
                    .get(..4)
                    .and_then(|c| c.try_into().ok())
                    .map_or(0, i32::from_ne_bytes);
                if code < 0 {
                    Part::Error(code.saturating_neg())
                } else {
                    Part::Done
                }
            }
            nl::NLMSG_OVERRUN => Part::Error(105), // ENOBUFS
            _ => Part::Data(body.get(nl::GENL_HDR..).unwrap_or_default()),
        })
    })
}

/// A connection to nl80211, opened at its first use and again after a
/// failure that may have left it out of step.
#[derive(Debug, Default)]
pub struct Nl80211 {
    conn: Option<imp::Conn>,
    seq: u32,
}

impl Nl80211 {
    /// Not connected yet.
    pub const fn new() -> Self {
        Self { conn: None, seq: 0 }
    }

    const fn next_seq(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    /// Sends a request and hands each reply message's attributes to `each`
    /// until the dump's end or the acknowledgement.
    fn exchange(
        &mut self,
        command: u8,
        dump: bool,
        attrs: &[(u16, &[u8])],
        mut each: impl FnMut(&[u8]),
    ) -> io::Result<()> {
        let seq = self.next_seq();
        if self.conn.is_none() {
            let resolve_seq = self.next_seq();
            self.conn = Some(imp::Conn::open(resolve_seq)?);
        }
        let conn = self
            .conn
            .as_mut()
            .ok_or_else(|| io::Error::other("no socket"))?;
        let msg = request(conn.family, seq, command, dump, attrs);
        match conn.exchange(&msg, seq, &mut each) {
            Ok(Ok(())) => Ok(()),
            // the kernel's answer: the socket is still in step
            Ok(Err(errno)) => Err(io::Error::from_raw_os_error(errno)),
            // a timeout, a truncated reply: it may not be
            Err(e) => {
                self.conn = None;
                Err(e)
            }
        }
    }

    /// Every station of interface `ifindex`.
    ///
    /// # Errors
    /// The kernel's (no such interface, no Wi-Fi), or the socket's.
    pub fn stations(&mut self, ifindex: u32) -> io::Result<Vec<Station>> {
        let mut out = Vec::new();
        let index = ifindex.to_ne_bytes();
        self.exchange(cmd::GET_STATION, true, &[(attr::IFINDEX, &index)], |a| {
            out.push(parse_station(a));
        })?;
        Ok(out)
    }

    /// Every channel's counters the radio of interface `ifindex` keeps.
    ///
    /// # Errors
    /// As [`Self::stations`].
    pub fn survey(&mut self, ifindex: u32) -> io::Result<Vec<Survey>> {
        let mut out = Vec::new();
        let index = ifindex.to_ne_bytes();
        self.exchange(cmd::GET_SURVEY, true, &[(attr::IFINDEX, &index)], |a| {
            out.extend(parse_survey(a));
        })?;
        Ok(out)
    }

    /// Interface `ifindex`'s channel.
    ///
    /// # Errors
    /// As [`Self::stations`].
    pub fn interface(&mut self, ifindex: u32) -> io::Result<Interface> {
        let mut out = None;
        let index = ifindex.to_ne_bytes();
        self.exchange(cmd::GET_INTERFACE, false, &[(attr::IFINDEX, &index)], |a| {
            out = Some(parse_interface(a));
        })?;
        out.ok_or_else(|| io::Error::other("no reply"))
    }

    /// Every interface the kernel's Wi-Fi knows.
    ///
    /// # Errors
    /// The kernel's, or the socket's.
    pub fn interfaces(&mut self) -> io::Result<Vec<IfaceInfo>> {
        let mut out = Vec::new();
        self.exchange(cmd::GET_INTERFACE, true, &[], |a| {
            out.push(parse_iface_info(a));
        })?;
        Ok(out)
    }

    /// The stations of every interface that serves devices
    /// ([`IfaceInfo::serves_devices`]), in the kernel's order; none when the
    /// kernel has no nl80211 (no Wi-Fi driver).
    ///
    /// # Errors
    /// As [`Self::interfaces`] and [`Self::stations`].
    pub fn ap_stations(&mut self) -> io::Result<Vec<Station>> {
        let ifaces = match self.interfaces() {
            Ok(i) => i,
            // the family's lookup said there's none (unconnected: an
            // interface dump's own ENOENT leaves the connection open)
            Err(e) if e.kind() == io::ErrorKind::NotFound && self.conn.is_none() => {
                return Ok(Vec::new());
            }
            Err(e) => return Err(e),
        };
        let mut out = Vec::new();
        for i in ifaces {
            if let Some(ifindex) = i.ifindex.filter(|_| i.serves_devices()) {
                out.extend(self.stations(ifindex)?);
            }
        }
        Ok(out)
    }

    /// Asks interface `ifindex`'s radio to scan, for any network (the
    /// wildcard SSID), with these `NL80211_SCAN_FLAG_*`s.
    ///
    /// # Errors
    /// The kernel's (`EBUSY` while another scan runs), or the socket's.
    pub fn trigger_scan(&mut self, ifindex: u32, flags: u32) -> io::Result<()> {
        let index = ifindex.to_ne_bytes();
        let f = flags.to_ne_bytes();
        // one SSID, empty: the wildcard (attribute 1 of the list, no bytes)
        let ssids = [4_u8, 0, 1, 0];
        self.exchange(
            cmd::TRIGGER_SCAN,
            false,
            &[
                (attr::IFINDEX, &index),
                (attr::SCAN_FLAGS, &f),
                (attr::SCAN_SSIDS, &ssids),
            ],
            |_| {},
        )
    }

    /// Interface `ifindex` as the dump lists it.
    ///
    /// # Errors
    /// As [`Self::stations`] (`ENODEV` for none).
    pub fn interface_info(&mut self, ifindex: u32) -> io::Result<IfaceInfo> {
        let mut out = None;
        let index = ifindex.to_ne_bytes();
        self.exchange(cmd::GET_INTERFACE, false, &[(attr::IFINDEX, &index)], |a| {
            out = Some(parse_iface_info(a));
        })?;
        out.ok_or_else(|| io::Error::other("no reply"))
    }

    /// Adds interface `ifname` of type `iftype` on radio `wiphy`.
    ///
    /// # Errors
    /// The kernel's (a name taken, a type the radio can't have now), or
    /// the socket's.
    pub fn new_interface(&mut self, wiphy: u32, ifname: &str, iftype: u32) -> io::Result<()> {
        let w = wiphy.to_ne_bytes();
        let t = iftype.to_ne_bytes();
        let mut name = ifname.as_bytes().to_vec();
        name.push(0);
        self.exchange(
            cmd::NEW_INTERFACE,
            false,
            &[(attr::WIPHY, &w), (attr::IFNAME, &name), (attr::IFTYPE, &t)],
            |_| {},
        )
    }

    /// Removes interface `ifindex`.
    ///
    /// # Errors
    /// As [`Self::stations`].
    pub fn del_interface(&mut self, ifindex: u32) -> io::Result<()> {
        let index = ifindex.to_ne_bytes();
        self.exchange(
            cmd::DEL_INTERFACE,
            false,
            &[(attr::IFINDEX, &index)],
            |_| {},
        )
    }

    /// Tunes interface `ifindex` (a monitor) to a channel: its primary
    /// (MHz), `enum nl80211_chan_width` and centre.
    ///
    /// # Errors
    /// The kernel's (a channel the radio may not use now), or the socket's.
    pub fn set_channel(
        &mut self,
        ifindex: u32,
        freq: u32,
        width: u32,
        center1: u32,
    ) -> io::Result<()> {
        let index = ifindex.to_ne_bytes();
        let (f, w, c) = (
            freq.to_ne_bytes(),
            width.to_ne_bytes(),
            center1.to_ne_bytes(),
        );
        self.exchange(
            cmd::SET_WIPHY,
            false,
            &[
                (attr::IFINDEX, &index),
                (attr::WIPHY_FREQ, &f),
                (attr::CHANNEL_WIDTH, &w),
                (attr::CENTER_FREQ1, &c),
            ],
            |_| {},
        )
    }

    /// What interface `ifindex`'s radio has heard (its scan cache).
    ///
    /// # Errors
    /// As [`Self::stations`].
    pub fn scan_results(&mut self, ifindex: u32) -> io::Result<Vec<Bss>> {
        let mut out = Vec::new();
        let index = ifindex.to_ne_bytes();
        self.exchange(cmd::GET_SCAN, true, &[(attr::IFINDEX, &index)], |a| {
            out.extend(parse_bss(a));
        })?;
        Ok(out)
    }

    /// Sets a station's airtime weight.
    ///
    /// # Errors
    /// The kernel's (`EOPNOTSUPP` where the driver doesn't share the air by
    /// weight), or the socket's.
    pub fn set_airtime_weight(
        &mut self,
        ifindex: u32,
        mac: [u8; 6],
        weight: u16,
    ) -> io::Result<()> {
        let index = ifindex.to_ne_bytes();
        let w = weight.to_ne_bytes();
        self.exchange(
            cmd::SET_STATION,
            false,
            &[
                (attr::IFINDEX, &index),
                (attr::MAC, &mac),
                (attr::AIRTIME_WEIGHT, &w),
            ],
            |_| {},
        )
    }
}

/// The request for nl80211's family number, to generic netlink's
/// controller.
pub fn family_request(seq: u32) -> Vec<u8> {
    request(
        nl::GENL_ID_CTRL,
        seq,
        nl::CTRL_CMD_GETFAMILY,
        false,
        &[(nl::CTRL_ATTR_FAMILY_NAME, b"nl80211\0")],
    )
}

/// nl80211's family number, from the controller's reply.
pub fn family_id(attrs: &[u8]) -> Option<u16> {
    attributes(attrs)
        .find(|(k, _)| *k == nl::CTRL_ATTR_FAMILY_ID)
        .and_then(|(_, v)| u16_of(v))
}

/// Hands the attributes of each reply message to request `seq` in a
/// datagram to `each`; `Ok(true)` once the reply is complete,
/// `Err(errno)` for the kernel's error.
///
/// # Errors
/// The kernel's error number.
pub fn read_reply(buf: &[u8], seq: u32, each: &mut dyn FnMut(&[u8])) -> Result<bool, i32> {
    for part in parts(buf, seq) {
        match part {
            Part::Data(a) => each(a),
            Part::Done => return Ok(true),
            Part::Error(errno) => return Err(errno),
            Part::Skip => {}
        }
    }
    Ok(false)
}

/// nl80211's scan events: a socket in its `scan` multicast group, opened
/// before a scan is asked for (one may end before a later listener
/// would hear it).
#[derive(Debug)]
pub struct ScanEvents {
    inner: imp::Events,
}

impl ScanEvents {
    /// Joins the scan group.
    ///
    /// # Errors
    /// No nl80211, or a group id the socket can't bind to (over 32).
    pub fn open() -> io::Result<Self> {
        imp::Events::open().map(|inner| Self { inner })
    }

    /// The next scan event, waiting up to `timeout`; `None` when none came.
    ///
    /// # Errors
    /// The socket's.
    #[allow(clippy::missing_const_for_fn, reason = "Linux's isn't const")]
    pub fn next(&mut self, timeout: std::time::Duration) -> io::Result<Option<ScanEvent>> {
        self.inner.next(timeout)
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io;
    use std::os::fd::OwnedFd;
    use std::time::Duration;

    use rustix::net::netlink::{self, SocketAddrNetlink};
    use rustix::net::sockopt::{self, Timeout};
    use rustix::net::{AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType};

    use super::{ScanEvent, family_id, family_request, group_id, nl, parse_scan_event, read_reply};

    /// How long a reply may take: the kernel answers at once, so this only
    /// stops a wedged driver from stopping the caller.
    const TIMEOUT: Duration = Duration::from_secs(2);
    /// Room for the biggest datagram the kernel sends a dump in (32 KiB).
    const BUF: usize = 32 * 1024;

    #[derive(Debug)]
    pub(super) struct Conn {
        fd: OwnedFd,
        pub(super) family: u16,
        buf: Vec<u8>,
    }

    impl Conn {
        pub(super) fn open(seq: u32) -> io::Result<Self> {
            let fd = rustix::net::socket_with(
                AddressFamily::NETLINK,
                SocketType::RAW,
                SocketFlags::CLOEXEC,
                Some(netlink::GENERIC),
            )?;
            rustix::net::bind(&fd, &SocketAddrNetlink::new(0, 0))?;
            sockopt::set_socket_timeout(&fd, Timeout::Recv, Some(TIMEOUT))?;
            sockopt::set_socket_timeout(&fd, Timeout::Send, Some(TIMEOUT))?;
            let mut conn = Self {
                fd,
                family: nl::GENL_ID_CTRL,
                buf: vec![0; BUF],
            };
            let ask = family_request(seq);
            let mut family = None;
            conn.exchange(&ask, seq, &mut |a| family = family_id(a))?
                .map_err(io::Error::from_raw_os_error)?;
            conn.family = family.ok_or_else(|| io::Error::other("no nl80211 family"))?;
            Ok(conn)
        }

        /// The kernel's answer (`Err(errno)` inside), or the socket's
        /// failure.
        pub(super) fn exchange(
            &mut self,
            msg: &[u8],
            seq: u32,
            each: &mut dyn FnMut(&[u8]),
        ) -> io::Result<Result<(), i32>> {
            let sent = rustix::net::sendto(
                &self.fd,
                msg,
                SendFlags::empty(),
                &SocketAddrNetlink::new(0, 0),
            )?;
            if sent != msg.len() {
                return Err(io::Error::other("short send"));
            }
            loop {
                let (got, full) =
                    match rustix::net::recv(&self.fd, self.buf.as_mut_slice(), RecvFlags::TRUNC) {
                        Ok(v) => v,
                        Err(e) if e == rustix::io::Errno::INTR => continue,
                        Err(e) => return Err(e.into()),
                    };
                if full > got {
                    return Err(io::Error::other("reply truncated"));
                }
                match read_reply(self.buf.get(..got).unwrap_or_default(), seq, each) {
                    Ok(true) => return Ok(Ok(())),
                    Ok(false) => {}
                    Err(errno) => return Ok(Err(errno)),
                }
            }
        }
    }

    /// A socket in nl80211's `scan` group.
    #[derive(Debug)]
    pub(super) struct Events {
        fd: OwnedFd,
        buf: Vec<u8>,
    }

    impl Events {
        pub(super) fn open() -> io::Result<Self> {
            // the group's id, from the controller
            let ctl = rustix::net::socket_with(
                AddressFamily::NETLINK,
                SocketType::RAW,
                SocketFlags::CLOEXEC,
                Some(netlink::GENERIC),
            )?;
            rustix::net::bind(&ctl, &SocketAddrNetlink::new(0, 0))?;
            sockopt::set_socket_timeout(&ctl, Timeout::Recv, Some(TIMEOUT))?;
            let mut conn = Conn {
                fd: ctl,
                family: nl::GENL_ID_CTRL,
                buf: vec![0; BUF],
            };
            let mut group = None;
            conn.exchange(&family_request(1), 1, &mut |a| {
                if family_id(a).is_some() {
                    group = group_id(a, "scan");
                }
            })?
            .map_err(io::Error::from_raw_os_error)?;
            let id = group.ok_or_else(|| io::Error::other("no scan group"))?;
            // rustix binds to groups by mask: ids 1 to 32 (keeps nl80211 100% safe)
            let mask = id
                .checked_sub(1)
                .filter(|bit| *bit < 32)
                .map(|bit| 1_u32 << bit)
                .ok_or_else(|| io::Error::other(format!("scan group {id} past 32")))?;
            let fd = rustix::net::socket_with(
                AddressFamily::NETLINK,
                SocketType::RAW,
                SocketFlags::CLOEXEC,
                Some(netlink::GENERIC),
            )?;
            rustix::net::bind(&fd, &SocketAddrNetlink::new(0, mask))?;
            Ok(Self {
                fd,
                buf: vec![0; BUF],
            })
        }

        pub(super) fn next(&mut self, timeout: Duration) -> io::Result<Option<ScanEvent>> {
            let deadline = std::time::Instant::now().checked_add(timeout);
            loop {
                let left = deadline
                    .and_then(|d| d.checked_duration_since(std::time::Instant::now()))
                    .filter(|l| !l.is_zero());
                let Some(left) = left else { return Ok(None) };
                sockopt::set_socket_timeout(&self.fd, Timeout::Recv, Some(left))?;
                let got = match rustix::net::recv(
                    &self.fd,
                    self.buf.as_mut_slice(),
                    RecvFlags::empty(),
                ) {
                    Ok((got, _)) => got,
                    Err(e) if e == rustix::io::Errno::AGAIN || e == rustix::io::Errno::INTR => {
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                // one datagram may hold several messages
                let mut rest = self.buf.get(..got).unwrap_or_default();
                while let Some(len) = rest
                    .get(..4)
                    .and_then(|l| l.try_into().ok())
                    .map(u32::from_ne_bytes)
                {
                    let len = usize::try_from(len).unwrap_or(0);
                    let Some(msg) = rest.get(..len).filter(|_| len >= nl::HDR) else {
                        break;
                    };
                    if let Some(ev) = parse_scan_event(msg) {
                        return Ok(Some(ev));
                    }
                    rest = rest.get(len.saturating_add(3) & !3..).unwrap_or_default();
                }
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::io;

    /// Never made: there is no nl80211 here.
    #[derive(Debug)]
    pub(super) struct Events {
        never: std::convert::Infallible,
    }

    impl Events {
        pub(super) fn open() -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub(super) const fn next(
            &self,
            _timeout: std::time::Duration,
        ) -> io::Result<Option<super::ScanEvent>> {
            match self.never {}
        }
    }

    /// Never made: there is no nl80211 here.
    #[derive(Debug)]
    pub(super) struct Conn {
        pub(super) family: u16,
        never: std::convert::Infallible,
    }

    impl Conn {
        pub(super) fn open(_seq: u32) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub(super) const fn exchange(
            &self,
            _msg: &[u8],
            _seq: u32,
            _each: &mut dyn FnMut(&[u8]),
        ) -> io::Result<Result<(), i32>> {
            match self.never {}
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn nla(kind: u16, payload: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&u16::try_from(payload.len() + 4).unwrap().to_ne_bytes());
        v.extend_from_slice(&kind.to_ne_bytes());
        v.extend_from_slice(payload);
        v.resize(align4(v.len()), 0);
        v
    }

    fn nested(kind: u16, inner: &[Vec<u8>]) -> Vec<u8> {
        nla(kind | 0x8000, &inner.concat())
    }

    #[test]
    fn a_station_as_the_kernel_sends_it() {
        let rate = nested(
            sta::TX_BITRATE,
            &[
                nla(rate::BITRATE, &12009_u16.to_ne_bytes()),
                nla(rate::BITRATE32, &12009_u32.to_ne_bytes()),
                nla(rate::HE_MCS, &[11]),
                nla(rate::HE_NSS, &[2]),
                nla(rate::WIDTH_80, &[]),
            ],
        );
        let chains = nested(sta::CHAIN_SIGNAL_AVG, &[nla(0, &[0xc6]), nla(1, &[0xc3])]);
        let info = nested(
            attr::STA_INFO,
            &[
                nla(sta::SIGNAL, &[0xc4]),
                nla(sta::SIGNAL_AVG, &[0xc5]),
                nla(sta::TX_PACKETS, &7_u32.to_ne_bytes()),
                nla(sta::TX_BYTES64, &(5_u64 << 33).to_ne_bytes()),
                nla(sta::TX_DURATION, &300_000_u64.to_ne_bytes()),
                nla(sta::AIRTIME_WEIGHT, &256_u16.to_ne_bytes()),
                nla(sta::CONNECTED_TIME, &3723_u32.to_ne_bytes()),
                rate,
                chains,
                nla(sta::TX_FAILED, &[1]), // too short: no value
            ],
        );
        let msg = [
            nla(attr::IFINDEX, &10_u32.to_ne_bytes()),
            nla(attr::MAC, &[2, 0, 0, 0, 2, 0xab]),
            info,
        ]
        .concat();
        let s = parse_station(&msg);
        assert_eq!(s.mac.map(format_mac).as_deref(), Some("02:00:00:00:02:ab"));
        assert_eq!(s.signal, Some(-60));
        assert_eq!(s.signal_avg, Some(-59));
        assert_eq!(s.tx_packets, Some(7));
        assert_eq!(s.tx_bytes64, Some(5 << 33));
        assert_eq!(s.tx_duration, Some(300_000));
        assert_eq!(s.airtime_weight, Some(256));
        assert_eq!(s.connected_time, Some(3723));
        assert_eq!(s.tx_failed, None);
        assert_eq!(s.chain_signal_avg, Some(vec![-58, -61]));
        let r = s.tx_bitrate.unwrap();
        assert_eq!(
            (r.bitrate32, r.he_mcs, r.he_nss, r.mhz),
            (Some(12009), Some(11), Some(2), 80)
        );
        assert_eq!(s.rx_bitrate, None);
    }

    #[test]
    fn surveys_and_interfaces() {
        let info = nested(
            attr::SURVEY_INFO,
            &[
                nla(survey::FREQUENCY, &5180_u32.to_ne_bytes()),
                nla(survey::NOISE, &[0xa4]),
                nla(survey::TIME, &120_u64.to_ne_bytes()),
                nla(survey::TIME_BUSY, &15_u64.to_ne_bytes()),
            ],
        );
        let s = parse_survey(&[nla(attr::IFINDEX, &[10, 0, 0, 0]), info].concat()).unwrap();
        assert_eq!(
            s,
            Survey {
                frequency: Some(5180),
                noise: Some(-92),
                time: Some(120),
                busy: Some(15),
                time_tx: None
            }
        );
        assert_eq!(parse_survey(&nla(attr::IFINDEX, &[10, 0, 0, 0])), None);
        let i = parse_interface(
            &[
                nla(attr::CHANNEL_WIDTH, &3_u32.to_ne_bytes()),
                nla(attr::CENTER_FREQ1, &5210_u32.to_ne_bytes()),
            ]
            .concat(),
        );
        assert_eq!(
            i,
            Interface {
                channel_width: Some(3),
                center_freq1: Some(5210)
            }
        );
    }

    #[test]
    fn requests_are_framed_as_libnl_frames_them() {
        let m = request(
            0x1c,
            7,
            cmd::GET_STATION,
            true,
            &[(attr::IFINDEX, &10_u32.to_ne_bytes())],
        );
        assert_eq!(m.len(), 16 + 4 + 8);
        assert_eq!(u32_of(&m), Some(28));
        assert_eq!(u16_of(&m[4..]), Some(0x1c));
        assert_eq!(u16_of(&m[6..]), Some(0x301));
        assert_eq!(u32_of(&m[8..]), Some(7));
        assert_eq!(&m[16..20], &[17, 1, 0, 0]);
        assert_eq!(
            attributes(&m[20..]).collect::<Vec<_>>(),
            vec![(3, &10_u32.to_ne_bytes()[..])]
        );
        // an odd-length payload is padded
        let m = request(0x10, 1, 3, false, &[(2, b"nl80211\0"), (9, b"abc")]);
        assert_eq!(m.len(), 16 + 4 + 12 + 8);
        assert_eq!(u16_of(&m[6..]), Some(5));
        let f = family_request(4);
        assert_eq!(&f[16..20], &[3, 1, 0, 0]);
        assert_eq!(
            attributes(&f[20..]).collect::<Vec<_>>(),
            vec![(2, &b"nl80211\0"[..])]
        );
        assert_eq!(
            family_id(
                &[(8_u16.to_ne_bytes()), (1_u16.to_ne_bytes())]
                    .concat()
                    .iter()
                    .copied()
                    .chain(0x1c_u16.to_ne_bytes())
                    .chain([0, 0])
                    .collect::<Vec<_>>()
            ),
            Some(0x1c)
        );
    }

    fn reply(kind: u16, seq: u32, body: &[u8]) -> Vec<u8> {
        let mut m = Vec::new();
        m.extend_from_slice(&u32::try_from(16 + body.len()).unwrap().to_ne_bytes());
        m.extend_from_slice(&kind.to_ne_bytes());
        m.extend_from_slice(&2_u16.to_ne_bytes());
        m.extend_from_slice(&seq.to_ne_bytes());
        m.extend_from_slice(&0_u32.to_ne_bytes());
        m.extend_from_slice(body);
        m.resize(align4(m.len()), 0);
        m
    }

    #[test]
    fn replies_end_with_done_or_an_error() {
        let data = [&[17_u8, 1, 0, 0][..], &nla(attr::MAC, &[1, 2, 3, 4, 5, 6])].concat();
        let buf = [
            reply(0x1c, 9, &data),
            reply(0x1c, 8, &data),
            reply(nl::NLMSG_DONE, 9, &0_i32.to_ne_bytes()),
        ]
        .concat();
        let mut seen = 0;
        assert!(
            read_reply(&buf, 9, &mut |a| {
                assert_eq!(parse_station(a).mac, Some([1, 2, 3, 4, 5, 6]));
                seen += 1;
            })
            .unwrap()
        );
        assert_eq!(seen, 1, "another request's reply is skipped");
        let err = reply(nl::NLMSG_ERROR, 3, &(-95_i32).to_ne_bytes());
        assert_eq!(read_reply(&err, 3, &mut |_| {}), Err(95));
        let ack = reply(nl::NLMSG_ERROR, 3, &0_i32.to_ne_bytes());
        assert!(read_reply(&ack, 3, &mut |_| {}).unwrap());
        assert!(!read_reply(&reply(0x1c, 3, &data), 3, &mut |_| {}).unwrap());
    }

    #[test]
    fn addresses() {
        assert_eq!(parse_mac("02:00:00:00:02:AB"), Some([2, 0, 0, 0, 2, 0xab]));
        assert_eq!(parse_mac("2:0:0:0:2:ab"), Some([2, 0, 0, 0, 2, 0xab]));
        for bad in [
            "",
            "02:00:00:00:02",
            "02:00:00:00:02:00:01",
            "02:00:00:00:02:100",
            "0g:00:00:00:00:00",
            "02::00:00:02:00",
        ] {
            assert_eq!(parse_mac(bad), None, "{bad}");
        }
        assert_eq!(format_mac([0xaa, 0, 0, 0, 0, 1]), "aa:00:00:00:00:01");
    }

    #[test]
    fn off_linux_it_says_so() {
        if !cfg!(target_os = "linux") {
            let mut n = Nl80211::new();
            assert_eq!(
                n.stations(1).unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
            assert_eq!(
                n.ap_stations().unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
        }
    }

    // ---- from milkflint-collectors' own reader, which devices-seen used ----

    #[test]
    fn reads_what_devices_seen_reads() {
        let family = [
            nla(nl::CTRL_ATTR_FAMILY_NAME, b"nl80211\0"),
            nla(nl::CTRL_ATTR_FAMILY_ID, &0x1c_u16.to_ne_bytes()),
        ]
        .concat();
        assert_eq!(family_id(&family), Some(0x1c));
        let i = parse_iface_info(
            &[
                nla(attr::IFINDEX, &9_u32.to_ne_bytes()),
                nla(attr::IFNAME, b"phy1-ap0\0"),
                nla(attr::IFTYPE, &IFTYPE_AP.to_ne_bytes()),
            ]
            .concat(),
        );
        assert_eq!(
            (i.ifindex, i.ifname.as_deref(), i.iftype),
            (Some(9), Some("phy1-ap0"), Some(IFTYPE_AP))
        );
        let s = parse_station(
            &[
                nla(attr::IFINDEX, &9_u32.to_ne_bytes()),
                nla(attr::MAC, &[2, 0, 0, 0, 2, 0]),
            ]
            .concat(),
        );
        assert_eq!(s.mac.map(format_mac).as_deref(), Some("02:00:00:00:02:00"));
        // the stations request
        let m = request(
            0x1c,
            1,
            cmd::GET_STATION,
            true,
            &[(attr::IFINDEX, &9_u32.to_ne_bytes())],
        );
        assert_eq!(m.len(), 16 + 4 + 8);
        assert_eq!(u16_of(&m[4..]), Some(0x1c));
    }

    #[test]
    fn only_access_points_serve_devices() {
        let i = |iftype, name: Option<&str>| IfaceInfo {
            ifindex: Some(9),
            ifname: name.map(str::to_owned),
            iftype: Some(iftype),
            ..IfaceInfo::default()
        };
        assert!(i(IFTYPE_AP, Some("phy0-ap0")).serves_devices());
        assert!(i(IFTYPE_AP_VLAN, Some("phy0-ap0.sta1")).serves_devices());
        // managed (a station of another network), monitor, mesh point
        for t in [2, 6, 7] {
            assert!(!i(t, Some("phy0-sta0")).serves_devices());
        }
        assert!(!i(IFTYPE_AP, None).serves_devices());
        assert!(!i(IFTYPE_AP, Some("")).serves_devices());
        assert!(!IfaceInfo::default().serves_devices());
    }

    proptest! {
        #[test]
        fn any_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..256), seq in any::<u32>()) {
            let _ = parse_station(&bytes);
            let _ = parse_survey(&bytes);
            let _ = parse_interface(&bytes);
            let _ = parse_iface_info(&bytes).serves_devices();
            let _ = family_id(&bytes);
            let _ = read_reply(&bytes, seq, &mut |a| { let _ = parse_station(a); });
            let _ = attributes(&bytes).count();
        }

        #[test]
        fn addresses_round_trip(mac in any::<[u8; 6]>()) {
            prop_assert_eq!(parse_mac(&format_mac(mac)), Some(mac));
        }
    }
}
