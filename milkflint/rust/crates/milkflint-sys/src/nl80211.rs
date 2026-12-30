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
//! Everything but opening the socket is plain code that tests run on any
//! host, playing the kernel ([`Nl80211`] fails with `Unsupported` off Linux).

use std::io;
use std::time::{Duration, Instant};

use crate::netlink::socket::{self, Protocol, Socket};
use crate::netlink::wire::{
    F_ACK, F_DUMP, F_REQUEST, NLMSG_DONE, NLMSG_ERROR, attribute, attributes, i32_of, message,
    messages, u16_of, u32_of, u64_of,
};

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

/// Generic netlink's own numbers.
mod genl {
    /// The size of its header: the command, its version (1), two pad bytes.
    pub(super) const HEADER: usize = 4;
    /// its controller, and what it's asked
    pub(super) const ID_CTRL: u16 = 0x10;
    pub(super) const CTRL_CMD_GETFAMILY: u8 = 3;
    pub(super) const CTRL_ATTR_FAMILY_ID: u16 = 1;
    pub(super) const CTRL_ATTR_FAMILY_NAME: u16 = 2;
    pub(super) const CTRL_ATTR_MCAST_GROUPS: u16 = 7;
    pub(super) const CTRL_ATTR_MCAST_GRP_NAME: u16 = 1;
    pub(super) const CTRL_ATTR_MCAST_GRP_ID: u16 = 2;
}

/// `NLMSG_NOOP`.
const NLMSG_NOOP: u16 = 1;
/// `NLMSG_OVERRUN`: some of the reply is lost.
const NLMSG_OVERRUN: u16 = 4;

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

/// The scan event in one message's body, if it is one.
pub fn scan_event(body: &[u8]) -> Option<ScanEvent> {
    let (header, attrs) = body.split_at_checked(genl::HEADER)?;
    let wiphy = attributes(attrs)
        .find(|(k, _)| *k == attr::WIPHY)
        .and_then(|(_, v)| u32_of(v));
    match *header.first()? {
        cmd::NEW_SCAN_RESULTS => Some(ScanEvent::Done(wiphy)),
        cmd::SCAN_ABORTED => Some(ScanEvent::Aborted(wiphy)),
        _ => None,
    }
}

/// A multicast group's id from the controller's reply about the family.
pub fn group_id(attrs: &[u8], name: &str) -> Option<u32> {
    let (_, groups) = attributes(attrs).find(|(k, _)| *k == genl::CTRL_ATTR_MCAST_GROUPS)?;
    attributes(groups).find_map(|(_, group)| {
        let mut id = None;
        let mut found = false;
        for (k, v) in attributes(group) {
            match k {
                genl::CTRL_ATTR_MCAST_GRP_NAME => {
                    found = v.split(|b| *b == 0).next() == Some(name.as_bytes());
                }
                genl::CTRL_ATTR_MCAST_GRP_ID => id = u32_of(v),
                _ => {}
            }
        }
        id.filter(|_| found)
    })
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

const fn u8_of(p: &[u8]) -> Option<u8> {
    p.first().copied()
}

fn i8_of(p: &[u8]) -> Option<i8> {
    p.first().map(|b| i8::from_ne_bytes([*b]))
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

/// A request to generic netlink family `family`: `command` and its
/// attributes. A dump asks for every object (ending with `NLMSG_DONE`),
/// anything else for the kernel's acknowledgement.
fn request(family: u16, seq: u32, command: u8, dump: bool, attrs: &[(u16, &[u8])]) -> Vec<u8> {
    let mut body = vec![command, 1, 0, 0];
    for (kind, payload) in attrs {
        attribute(&mut body, *kind, payload);
    }
    let flags = F_REQUEST | if dump { F_DUMP } else { F_ACK };
    message(family, flags, seq, &body)
}

/// Hands the attributes of each reply message to request `seq` in a
/// datagram to `each`; `Ok(true)` once the reply is complete.
///
/// # Errors
/// The kernel's error number.
pub fn read_reply(datagram: &[u8], seq: u32, each: &mut dyn FnMut(&[u8])) -> Result<bool, i32> {
    for m in messages(datagram).filter(|m| m.seq == seq) {
        match m.kind {
            NLMSG_ERROR | NLMSG_DONE => return m.verdict().map(|()| true),
            NLMSG_OVERRUN => return Err(105), // ENOBUFS
            NLMSG_NOOP => {}
            _ => each(m.body.get(genl::HEADER..).unwrap_or_default()),
        }
    }
    Ok(false)
}

/// Sends request `seq` and reads the kernel's answer: its own error number
/// inside, the socket's failure outside.
fn exchange(
    socket: &mut Socket,
    request: &[u8],
    seq: u32,
    each: &mut dyn FnMut(&[u8]),
) -> io::Result<Result<(), i32>> {
    socket.send(request)?;
    loop {
        match read_reply(socket.recv()?, seq, each) {
            Ok(true) => return Ok(Ok(())),
            Ok(false) => {}
            Err(errno) => return Ok(Err(errno)),
        }
    }
}

/// A socket, and the number nl80211 has with this kernel.
#[derive(Debug)]
struct Conn {
    socket: Socket,
    family: u16,
}

impl Conn {
    /// Asks generic netlink's controller for nl80211's number, and its
    /// `scan` group's.
    fn open(mut socket: Socket, seq: u32) -> io::Result<(Self, Option<u32>)> {
        let ask = request(
            genl::ID_CTRL,
            seq,
            genl::CTRL_CMD_GETFAMILY,
            false,
            &[(genl::CTRL_ATTR_FAMILY_NAME, b"nl80211\0")],
        );
        let mut found = (None, None);
        exchange(&mut socket, &ask, seq, &mut |a| {
            found = (family_id(a), group_id(a, "scan"));
        })?
        .map_err(io::Error::from_raw_os_error)?;
        let family = found
            .0
            .ok_or_else(|| io::Error::other("no nl80211 family"))?;
        Ok((Self { socket, family }, found.1))
    }
}

/// A connection to nl80211, opened at its first use and again after a
/// failure that may have left it out of step.
#[derive(Debug, Default)]
pub struct Nl80211 {
    conn: Option<Conn>,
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
        let mut conn = if let Some(conn) = self.conn.take() {
            conn
        } else {
            let socket = Socket::new(socket::open(Protocol::Generic, 0)?)?;
            Conn::open(socket, self.next_seq())?.0
        };
        let seq = self.next_seq();
        let ask = request(conn.family, seq, command, dump, attrs);
        // a timeout, a truncated reply: the socket may be out of step, and
        // is dropped
        let answer = exchange(&mut conn.socket, &ask, seq, &mut each)?;
        // the kernel's own error leaves it in step
        self.conn = Some(conn);
        answer.map_err(io::Error::from_raw_os_error)
    }

    /// A request about interface `ifindex` that only has an acknowledgement.
    fn change(&mut self, command: u8, ifindex: u32, attrs: &[(u16, &[u8])]) -> io::Result<()> {
        let index = ifindex.to_ne_bytes();
        let mut all = vec![(attr::IFINDEX, &index[..])];
        all.extend_from_slice(attrs);
        self.exchange(command, false, &all, |_| {})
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
        // one SSID, empty: the wildcard
        let mut ssids = Vec::new();
        attribute(&mut ssids, 1, &[]);
        self.change(
            cmd::TRIGGER_SCAN,
            ifindex,
            &[
                (attr::SCAN_FLAGS, &flags.to_ne_bytes()),
                (attr::SCAN_SSIDS, &ssids),
            ],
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
        self.change(cmd::DEL_INTERFACE, ifindex, &[])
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
        self.change(
            cmd::SET_WIPHY,
            ifindex,
            &[
                (attr::WIPHY_FREQ, &freq.to_ne_bytes()),
                (attr::CHANNEL_WIDTH, &width.to_ne_bytes()),
                (attr::CENTER_FREQ1, &center1.to_ne_bytes()),
            ],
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
        self.change(
            cmd::SET_STATION,
            ifindex,
            &[
                (attr::MAC, &mac),
                (attr::AIRTIME_WEIGHT, &weight.to_ne_bytes()),
            ],
        )
    }
}

/// nl80211's family number, from the controller's reply.
pub fn family_id(attrs: &[u8]) -> Option<u16> {
    attributes(attrs)
        .find(|(k, _)| *k == genl::CTRL_ATTR_FAMILY_ID)
        .and_then(|(_, v)| u16_of(v))
}

/// nl80211's scan events: a socket in its `scan` multicast group, opened
/// before a scan is asked for (one may end before a later listener
/// would hear it).
#[derive(Debug)]
pub struct ScanEvents {
    socket: Socket,
}

impl ScanEvents {
    /// Joins the scan group.
    ///
    /// # Errors
    /// No nl80211, or a group id the socket can't bind to (over 32).
    pub fn open() -> io::Result<Self> {
        let (_, group) = Conn::open(Socket::new(socket::open(Protocol::Generic, 0)?)?, 1)?;
        let socket = Socket::new(socket::open(Protocol::Generic, group_bit(group)?)?)?;
        Ok(Self { socket })
    }

    /// The next scan event, waiting up to `timeout`; `None` when none came.
    ///
    /// # Errors
    /// The socket's.
    pub fn next(&mut self, timeout: Duration) -> io::Result<Option<ScanEvent>> {
        let start = Instant::now();
        loop {
            let left = timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Ok(None);
            }
            self.socket.wait_up_to(left)?;
            let datagram = match self.socket.recv() {
                Ok(d) => d,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(e) => return Err(e),
            };
            if let Some(event) = messages(datagram).find_map(|m| scan_event(m.body)) {
                return Ok(Some(event));
            }
        }
    }
}

/// The bit a socket binds to multicast group `id` with: it can to ids 1 to
/// 32 (rustix has no other way, without `unsafe`).
fn group_bit(id: Option<u32>) -> io::Result<u32> {
    let id = id.ok_or_else(|| io::Error::other("no scan group"))?;
    id.checked_sub(1)
        .and_then(|bit| 1_u32.checked_shl(bit))
        .ok_or_else(|| io::Error::other(format!("scan group {id} past 32")))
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
        attribute(&mut v, kind, payload);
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
    fn a_channels_survey() {
        let info = nested(
            attr::SURVEY_INFO,
            &[
                nla(survey::FREQUENCY, &5180_u32.to_ne_bytes()),
                nla(survey::NOISE, &[0xa4]),
                nla(survey::TIME, &120_u64.to_ne_bytes()),
                nla(survey::TIME_BUSY, &15_u64.to_ne_bytes()),
                nla(0x3000, b"unknown"),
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
    }

    fn reply(kind: u16, seq: u32, body: &[u8]) -> Vec<u8> {
        message(kind, 2, seq, body)
    }

    #[test]
    fn replies_end_with_done_or_an_error() {
        let data = [&[17_u8, 1, 0, 0][..], &nla(attr::MAC, &[1, 2, 3, 4, 5, 6])].concat();
        let buf = [
            reply(0x1c, 9, &data),
            reply(0x1c, 8, &data),
            reply(NLMSG_DONE, 9, &0_i32.to_ne_bytes()),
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
        let err = reply(NLMSG_ERROR, 3, &(-95_i32).to_ne_bytes());
        assert_eq!(read_reply(&err, 3, &mut |_| {}), Err(95));
        let ack = reply(NLMSG_ERROR, 3, &0_i32.to_ne_bytes());
        assert!(read_reply(&ack, 3, &mut |_| {}).unwrap());
        assert!(!read_reply(&reply(0x1c, 3, &data), 3, &mut |_| {}).unwrap());
        let nothing = reply(NLMSG_NOOP, 3, &[]);
        assert_eq!(read_reply(&nothing, 3, &mut |_| panic!()), Ok(false));
        let lost = reply(NLMSG_OVERRUN, 3, &[]);
        assert_eq!(read_reply(&lost, 3, &mut |_| {}), Err(105));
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
            nla(genl::CTRL_ATTR_FAMILY_NAME, b"nl80211\0"),
            nla(genl::CTRL_ATTR_FAMILY_ID, &0x1c_u16.to_ne_bytes()),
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

    /// What the played kernel was asked: the message's type (the family),
    /// the command and the attributes.
    type Asked = (u16, u8, Vec<(u16, Vec<u8>)>);

    /// The datagrams a request (by its number) is answered with.
    type Answer = fn(u32) -> Vec<Vec<u8>>;

    /// A connection to a kernel that is `answers`: the datagrams for each
    /// request in turn, their messages given by the request's number. The
    /// thread ends with what it was asked.
    fn kernel(answers: Vec<Answer>) -> (Socket, std::thread::JoinHandle<Vec<Asked>>) {
        let (fd, theirs) = socket::pair().unwrap();
        let played = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for answer in answers {
                let mut buf = [0; 512];
                let n = theirs.recv(&mut buf).unwrap();
                let m = messages(&buf[..n]).next().unwrap();
                let attrs = attributes(&m.body[genl::HEADER..]);
                let attrs = attrs.map(|(k, v)| (k, v.to_vec())).collect();
                asked.push((m.kind, m.body[0], attrs));
                for datagram in answer(m.seq) {
                    let _ = theirs.send(&datagram).unwrap();
                }
            }
            asked
        });
        (Socket::new(fd).unwrap(), played)
    }

    /// One of a reply's messages.
    fn data(seq: u32, attrs: &[Vec<u8>]) -> Vec<u8> {
        reply(
            0x1c,
            seq,
            &[&[1, 1, 0, 0][..], &attrs.concat()[..]].concat(),
        )
    }

    fn done(seq: u32) -> Vec<u8> {
        reply(NLMSG_DONE, seq, &[0; 4])
    }

    fn says(seq: u32, errno: i32) -> Vec<Vec<u8>> {
        vec![reply(NLMSG_ERROR, seq, &(-errno).to_ne_bytes())]
    }

    /// The controller's reply: nl80211 is 0x1c, its scan group 6.
    fn controller(seq: u32) -> Vec<Vec<u8>> {
        let group = |id: u32, name: &[u8]| {
            nested(
                1,
                &[
                    nla(genl::CTRL_ATTR_MCAST_GRP_ID, &id.to_ne_bytes()),
                    nla(genl::CTRL_ATTR_MCAST_GRP_NAME, name),
                    nla(0x3000, b"unknown"),
                ],
            )
        };
        let family = data(
            seq,
            &[
                nla(genl::CTRL_ATTR_FAMILY_NAME, b"nl80211\0"),
                nla(genl::CTRL_ATTR_FAMILY_ID, &0x1c_u16.to_ne_bytes()),
                nested(
                    genl::CTRL_ATTR_MCAST_GROUPS,
                    &[group(5, b"config\0"), group(6, b"scan\0")],
                ),
            ],
        );
        [vec![family], says(seq, 0)].concat()
    }

    /// An open connection whose next requests get `answers`.
    fn connected(answers: Vec<Answer>) -> (Nl80211, std::thread::JoinHandle<Vec<Asked>>) {
        let (socket, played) = kernel(answers);
        let conn = Some(Conn {
            socket,
            family: 0x1c,
        });
        (Nl80211 { conn, seq: 40 }, played)
    }

    fn iface(seq: u32, index: u32, iftype: u32) -> Vec<u8> {
        data(
            seq,
            &[
                nla(attr::IFINDEX, &index.to_ne_bytes()),
                nla(attr::IFNAME, b"phy0-ap0\0"),
                nla(attr::IFTYPE, &iftype.to_ne_bytes()),
                nla(attr::WIPHY, &0_u32.to_ne_bytes()),
                nla(attr::MAC, &[2, 0, 0, 0, 0, 9]),
                nla(attr::WIPHY_FREQ, &5180_u32.to_ne_bytes()),
                nla(attr::CHANNEL_WIDTH, &3_u32.to_ne_bytes()),
                nla(attr::CENTER_FREQ1, &5210_u32.to_ne_bytes()),
                nla(attr::SSID, b"home"),
                nla(0x3000, b"unknown"),
            ],
        )
    }

    #[test]
    fn the_family_is_looked_up_first() {
        let (socket, played) = kernel(vec![controller]);
        let (conn, group) = Conn::open(socket, 1).unwrap();
        assert_eq!((conn.family, group), (0x1c, Some(6)));
        let name = (genl::CTRL_ATTR_FAMILY_NAME, b"nl80211\0".to_vec());
        let ask = (genl::ID_CTRL, genl::CTRL_CMD_GETFAMILY, vec![name]);
        assert_eq!(played.join().unwrap(), [ask]);
        // no Wi-Fi driver, and a reply without the number
        let (socket, _played) = kernel(vec![|seq| says(seq, 2)]);
        let none = Conn::open(socket, 1).unwrap_err();
        assert_eq!(none.kind(), io::ErrorKind::NotFound);
        let (socket, _played) = kernel(vec![|seq| says(seq, 0)]);
        let odd = Conn::open(socket, 1).unwrap_err();
        assert_eq!(odd.to_string(), "no nl80211 family");
    }

    #[test]
    fn the_stations_of_what_serves_devices() {
        let (mut nl, played) = connected(vec![
            // an access point, a station interface and one with no number
            |seq| {
                let unnumbered = data(seq, &[nla(attr::IFTYPE, &IFTYPE_AP.to_ne_bytes())]);
                vec![
                    [iface(seq, 9, IFTYPE_AP), iface(seq, 10, 2)].concat(),
                    unnumbered,
                    done(seq),
                ]
            },
            |seq| {
                let station = |last| data(seq, &[nla(attr::MAC, &[2, 0, 0, 0, 0, last])]);
                vec![[station(1), station(2)].concat(), done(seq)]
            },
            |seq| says(seq, 19),
        ]);
        let stations = nl.ap_stations().unwrap();
        let last: Vec<_> = stations
            .iter()
            .filter_map(|s| s.mac.map(|m| m[5]))
            .collect();
        assert_eq!(last, [1, 2]);
        // the kernel's own error keeps the connection
        let gone = nl.stations(9).unwrap_err();
        assert!(gone.raw_os_error() == Some(19) && nl.conn.is_some());
        let index = |n: u32| vec![(attr::IFINDEX, n.to_ne_bytes().to_vec())];
        assert_eq!(
            played.join().unwrap(),
            [
                (0x1c, cmd::GET_INTERFACE, vec![]),
                (0x1c, cmd::GET_STATION, index(9)),
                (0x1c, cmd::GET_STATION, index(9)),
            ]
        );
        // a dead socket doesn't
        assert!(nl.stations(9).is_err() && nl.conn.is_none());
    }

    #[test]
    fn a_list_refused_is_no_list() {
        // ENOENT for the dump itself, on an open connection
        let (mut nl, _played) = connected(vec![|seq| says(seq, 2)]);
        let e = nl.ap_stations().unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn one_interface_a_survey_and_a_scan() {
        let (mut nl, _played) = connected(vec![
            |seq| [vec![iface(seq, 9, IFTYPE_MONITOR)], says(seq, 0)].concat(),
            |seq| says(seq, 0),
            |seq| {
                let on = nested(
                    attr::SURVEY_INFO,
                    &[
                        nla(survey::FREQUENCY, &5180_u32.to_ne_bytes()),
                        nla(survey::TIME_TX, &3_u64.to_ne_bytes()),
                    ],
                );
                vec![data(seq, &[on]), data(seq, &[]), done(seq)]
            },
            |seq| {
                let heard = nested(
                    attr::BSS,
                    &[
                        nla(bss::BSSID, &[2, 0, 0, 0, 0, 7]),
                        nla(bss::FREQUENCY, &2412_u32.to_ne_bytes()),
                        nla(bss::BEACON_INTERVAL, &100_u16.to_ne_bytes()),
                        nla(bss::CAPABILITY, &0x0411_u16.to_ne_bytes()),
                        nla(bss::SIGNAL_MBM, &(-4500_i32).to_ne_bytes()),
                        nla(bss::SEEN_MS_AGO, &20_i32.to_ne_bytes()),
                        // a whole element, and one cut short
                        nla(bss::INFORMATION_ELEMENTS, &[0, 2, b'h', b'i', 3, 9, 1]),
                        nla(bss::BEACON_IES, &[0]),
                        nla(99, &[0]),
                    ],
                );
                vec![data(seq, &[heard]), done(seq)]
            },
        ]);
        assert_eq!(
            nl.interface_info(9).unwrap(),
            IfaceInfo {
                ifindex: Some(9),
                ifname: Some("phy0-ap0".to_owned()),
                iftype: Some(IFTYPE_MONITOR),
                wiphy: Some(0),
                mac: Some([2, 0, 0, 0, 0, 9]),
                wiphy_freq: Some(5180),
                channel_width: Some(3),
                center_freq1: Some(5210),
                ssid: Some("home".to_owned()),
            }
        );
        assert_eq!(nl.interface_info(9).unwrap_err().to_string(), "no reply");
        let channels = nl.survey(9).unwrap();
        let on = Survey {
            frequency: Some(5180),
            time_tx: Some(3),
            ..Survey::default()
        };
        assert_eq!(channels, [on]);
        let name = Ie {
            kind: 0,
            data: b"hi".to_vec(),
        };
        assert_eq!(
            nl.scan_results(9).unwrap(),
            [Bss {
                bssid: Some([2, 0, 0, 0, 0, 7]),
                frequency: Some(2412),
                beacon_interval: Some(100),
                capability: Some(0x0411),
                signal_mbm: Some(-4500),
                seen_ms_ago: Some(20),
                information_elements: Some(vec![name]),
                beacon_ies: None,
            }]
        );
    }

    #[test]
    fn changes_say_what_they_change() {
        let ok: Answer = |seq| says(seq, 0);
        // the kernel gives the interface it made
        let made: Answer = |seq| [vec![iface(seq, 9, IFTYPE_MONITOR)], says(seq, 0)].concat();
        let (mut nl, played) = connected(vec![ok, made, ok, ok, |seq| says(seq, 95)]);
        nl.trigger_scan(9, SCAN_FLAG_AP).unwrap();
        nl.new_interface(1, "mon0", IFTYPE_MONITOR).unwrap();
        nl.set_channel(9, 5180, 3, 5210).unwrap();
        nl.del_interface(9).unwrap();
        let e = nl.set_airtime_weight(9, [2, 0, 0, 0, 0, 7], 512);
        assert_eq!(e.unwrap_err().raw_os_error(), Some(95));
        let n = |kind, v: u32| (kind, v.to_ne_bytes().to_vec());
        let index = n(attr::IFINDEX, 9);
        let wildcard = vec![4, 0, 1, 0];
        let want = [
            (
                cmd::TRIGGER_SCAN,
                vec![
                    index.clone(),
                    n(attr::SCAN_FLAGS, SCAN_FLAG_AP),
                    (attr::SCAN_SSIDS, wildcard),
                ],
            ),
            (
                cmd::NEW_INTERFACE,
                vec![
                    n(attr::WIPHY, 1),
                    (attr::IFNAME, b"mon0\0".to_vec()),
                    n(attr::IFTYPE, IFTYPE_MONITOR),
                ],
            ),
            (
                cmd::SET_WIPHY,
                vec![
                    index.clone(),
                    n(attr::WIPHY_FREQ, 5180),
                    n(attr::CHANNEL_WIDTH, 3),
                    n(attr::CENTER_FREQ1, 5210),
                ],
            ),
            (cmd::DEL_INTERFACE, vec![index.clone()]),
            (
                cmd::SET_STATION,
                vec![
                    index,
                    (attr::MAC, vec![2, 0, 0, 0, 0, 7]),
                    (attr::AIRTIME_WEIGHT, 512_u16.to_ne_bytes().to_vec()),
                ],
            ),
        ];
        let want = want.map(|(command, attrs)| (0x1c, command, attrs));
        assert_eq!(played.join().unwrap(), want);
    }

    #[test]
    fn a_scans_end_is_waited_for() {
        let (fd, theirs) = socket::pair().unwrap();
        let mut events = ScanEvents {
            socket: Socket::new(fd).unwrap(),
        };
        let event =
            |command: u8, attrs: &[u8]| reply(0x1c, 0, &[&[command, 1, 0, 0], attrs].concat());
        let radio = nla(attr::WIPHY, &1_u32.to_ne_bytes());
        // a scan's start first, and two ends in one datagram
        let _ = theirs.send(&event(cmd::TRIGGER_SCAN, &radio)).unwrap();
        let two = [
            event(cmd::NEW_SCAN_RESULTS, &radio),
            event(cmd::SCAN_ABORTED, &[]),
        ];
        let _ = theirs.send(&two.concat()).unwrap();
        let _ = theirs.send(&two[1]).unwrap();
        let long = Duration::from_secs(5);
        assert_eq!(events.next(long).unwrap(), Some(ScanEvent::Done(Some(1))));
        assert_eq!(events.next(long).unwrap(), Some(ScanEvent::Aborted(None)));
        assert_eq!(events.next(Duration::from_millis(5)).unwrap(), None);
        drop(theirs);
        #[cfg(target_os = "macos")]
        assert!(events.next(long).is_err());
    }

    #[test]
    fn the_groups_a_socket_binds_to() {
        let bit = |id| group_bit(id).map_err(|e| e.to_string());
        assert_eq!((bit(Some(1)), bit(Some(32))), (Ok(1), Ok(1 << 31)));
        for id in [0, 33] {
            assert_eq!(bit(Some(id)), Err(format!("scan group {id} past 32")));
        }
        assert_eq!(bit(None), Err("no scan group".to_owned()));
    }

    /// The container's kernel has no Wi-Fi.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_kernel_without_wifi() {
        let mut nl = Nl80211::new();
        assert_eq!(nl.ap_stations().unwrap(), []);
        let none = ScanEvents::open().unwrap_err();
        assert_eq!(none.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn rates_errors_and_elements() {
        for (flag, mhz) in [
            (0, 20),
            (rate::WIDTH_40, 40),
            (rate::WIDTH_80P80, 160),
            (rate::WIDTH_160, 160),
            (rate::WIDTH_320, 320),
        ] {
            assert_eq!(rate_info(&nla(flag, &[])).mhz, mhz);
        }
        let all = [
            nla(rate::MCS, &[1]),
            nla(rate::VHT_MCS, &[2]),
            nla(rate::VHT_NSS, &[3]),
            nla(rate::EHT_MCS, &[4]),
            nla(rate::EHT_NSS, &[5]),
        ];
        let r = rate_info(&all.concat());
        assert_eq!(
            (r.mcs, r.vht_mcs, r.vht_nss, r.eht_mcs, r.eht_nss),
            (Some(1), Some(2), Some(3), Some(4), Some(5))
        );
        assert_eq!(
            error_text(&io::Error::from_raw_os_error(16)),
            "Resource busy"
        );
        assert_eq!(error_text(&io::Error::other("no reply")), "no reply");
        assert_eq!(parse_ies(&[]), None);
    }

    #[test]
    fn every_counter_of_a_station() {
        let n = |kind, v: u32| nla(kind, &v.to_ne_bytes());
        let long = |kind, v: u64| nla(kind, &v.to_ne_bytes());
        let info = nested(
            attr::STA_INFO,
            &[
                n(sta::INACTIVE_TIME, 1),
                n(sta::RX_BYTES, 2),
                n(sta::TX_BYTES, 3),
                n(sta::RX_PACKETS, 4),
                n(sta::TX_RETRIES, 5),
                long(sta::RX_BYTES64, 6),
                long(sta::RX_DURATION, 7),
                nested(
                    sta::RX_BITRATE,
                    &[nla(rate::BITRATE, &60_u16.to_ne_bytes())],
                ),
                nested(sta::CHAIN_SIGNAL, &[nla(0, &[0xc6])]),
                nla(0x3000, &[]),
            ],
        );
        let six_mbit = RateInfo {
            bitrate: Some(60),
            mhz: 20,
            ..RateInfo::default()
        };
        assert_eq!(
            parse_station(&info),
            Station {
                inactive_time: Some(1),
                rx_bytes: Some(2),
                tx_bytes: Some(3),
                rx_packets: Some(4),
                tx_retries: Some(5),
                rx_bytes64: Some(6),
                rx_duration: Some(7),
                rx_bitrate: Some(six_mbit),
                chain_signal: Some(vec![-58]),
                ..Station::default()
            }
        );
    }

    proptest! {
        #[test]
        fn any_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..256), seq in any::<u32>()) {
            let _ = parse_station(&bytes);
            let _ = parse_survey(&bytes);
            let _ = parse_bss(&bytes);
            let _ = (scan_event(&bytes), group_id(&bytes, "scan"));
            let _ = parse_iface_info(&bytes).serves_devices();
            let _ = family_id(&bytes);
            let _ = read_reply(&bytes, seq, &mut |a| { let _ = parse_station(a); });
        }

        #[test]
        fn addresses_round_trip(mac in any::<[u8; 6]>()) {
            prop_assert_eq!(parse_mac(&format_mac(mac)), Some(mac));
        }
    }
}
