//! What a scan heard, as the page lists it, without input or output.
//!
//! Information elements are parsed as IEEE 802.11-2020 9.4.2 lays them
//! out: a port of `features/wifi-scan/bin/wifi-scan`'s parser, element for
//! element.
//!
//! One difference on purpose: [`text`] reads UTF-8 as Rust does, so an
//! overlong sequence, a surrogate or a code point past U+10FFFF becomes
//! U+FFFD; the ucode kept those bytes, which broke the JSON it meant to keep
//! valid.

use milkflint_core::uc::trim;
use milkflint_sys::nl80211::{Bss, Ie, format_mac};
use serde_json::{Map, Value, json};

/// `nl80211_chan_width` → MHz (80+80 counted as 160).
pub fn chan_width(w: Option<u32>) -> Option<u32> {
    match w? {
        0 | 1 => Some(20),
        2 => Some(40),
        3 => Some(80),
        4 | 5 => Some(160),
        13 => Some(320),
        _ => None,
    }
}

const fn cipher(t: u8) -> Option<&'static str> {
    match t {
        1 => Some("wep40"),
        2 => Some("tkip"),
        4 => Some("ccmp"),
        5 => Some("wep104"),
        8 => Some("gcmp"),
        9 => Some("gcmp256"),
        10 => Some("ccmp256"),
        _ => None,
    }
}

const fn akm(t: u8) -> Option<&'static str> {
    match t {
        1 => Some("eap"),
        2 => Some("psk"),
        3 => Some("ft-eap"),
        4 => Some("ft-psk"),
        5 => Some("eap-sha256"),
        6 => Some("psk-sha256"),
        8 => Some("sae"),
        9 => Some("ft-sae"),
        11 => Some("eap-suite-b"),
        12 => Some("eap-suite-b-192"),
        18 => Some("owe"),
        24 => Some("sae-ext"),
        25 => Some("ft-sae-ext"),
        _ => None,
    }
}

// WPA (version 1) uses Microsoft's OUI and its own numbers
const fn wpa_cipher(t: u8) -> Option<&'static str> {
    match t {
        2 => Some("tkip"),
        4 => Some("ccmp"),
        _ => None,
    }
}

const fn wpa_akm(t: u8) -> Option<&'static str> {
    match t {
        1 => Some("eap"),
        2 => Some("psk"),
        _ => None,
    }
}

const OUI_IEEE: [u8; 3] = [0x00, 0x0f, 0xac];
const OUI_MS: [u8; 3] = [0x00, 0x50, 0xf2];

/// WPS attributes worth showing: what the network's own device says it is.
const fn wps_attr(t: u16) -> Option<&'static str> {
    match t {
        4113 => Some("name"),
        4129 => Some("manufacturer"),
        4131 => Some("model"),
        4132 => Some("model_number"),
        _ => None,
    }
}

fn u8_at(s: &[u8], o: usize) -> u8 {
    s.get(o).copied().unwrap_or(0)
}

fn u16le(s: &[u8], o: usize) -> u16 {
    u16::from(u8_at(s, o)) | (u16::from(u8_at(s, o.saturating_add(1))) << 8)
}

fn u16be(s: &[u8], o: usize) -> u16 {
    (u16::from(u8_at(s, o)) << 8) | u16::from(u8_at(s, o.saturating_add(1)))
}

/// `ucode`'s `substr(s, o, len)` on bytes, clamped.
fn sub(s: &[u8], o: usize, len: usize) -> &[u8] {
    let from = o.min(s.len());
    let to = from.saturating_add(len).min(s.len());
    s.get(from..to).unwrap_or_default()
}

/// The band of a primary channel, `None` for none MilkFlint knows.
pub const fn band_of(mhz: u32) -> Option<&'static str> {
    if mhz >= 2400 && mhz < 2500 {
        Some("2g")
    } else if mhz >= 5925 && mhz <= 7125 {
        Some("6g")
    } else if mhz >= 4900 && mhz < 5925 {
        Some("5g")
    } else {
        None
    }
}

/// The channel number of a frequency (integer division, as ucode's).
pub const fn channel_of(mhz: i64) -> i64 {
    if mhz == 2484 {
        14
    } else if mhz < 2500 {
        mhz.saturating_sub(2407).wrapping_div(5)
    } else if mhz == 5935 {
        2
    } else if mhz > 5950 {
        mhz.saturating_sub(5950).wrapping_div(5)
    } else {
        mhz.saturating_sub(5000).wrapping_div(5)
    }
}

/// The frequency of a channel in a band.
pub const fn mhz_of(band: &str, ch: i64) -> i64 {
    let step = ch.saturating_mul(5);
    match band.as_bytes() {
        b"2g" if ch == 14 => 2484,
        b"2g" => step.saturating_add(2407),
        b"6g" if ch == 2 => 5935,
        b"6g" => step.saturating_add(5950),
        _ => step.saturating_add(5000),
    }
}

/// `s` as valid UTF-8: control characters left out, broken sequences as
/// U+FFFD (an SSID is any 32 bytes, and the JSON has to parse).
pub fn text(s: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(&b) = s.get(i) {
        let len = if b < 0x80 {
            1
        } else if b & 0xe0 == 0xc0 {
            2
        } else if b & 0xf0 == 0xe0 {
            3
        } else if b & 0xf8 == 0xf0 {
            4
        } else {
            0
        };
        let seq = s.get(i..i.saturating_add(len)).filter(|_| len > 0);
        if let Some(ch) = seq.and_then(|q| std::str::from_utf8(q).ok()) {
            if len > 1 || (b >= 0x20 && b != 0x7f) {
                out.push_str(ch);
            }
            i = i.saturating_add(len);
        } else {
            out.push('\u{fffd}');
            i = i.saturating_add(1);
        }
    }
    out
}

/// A suite list (count, then 4-byte OUI + type) from offset `o`: the names
/// known, once each, and where the list claimed to end.
fn suites(
    data: &[u8],
    o: usize,
    oui: [u8; 3],
    names: fn(u8) -> Option<&'static str>,
) -> (Vec<&'static str>, usize) {
    let n = usize::from(u16le(data, o));
    let mut list = Vec::new();
    for i in 0..n {
        let p = o.saturating_add(2).saturating_add(i.saturating_mul(4));
        if p.saturating_add(4) > data.len() {
            break;
        }
        let name = (sub(data, p, 3) == oui)
            .then(|| names(u8_at(data, p.saturating_add(3))))
            .flatten();
        if let Some(name) = name
            && !list.contains(&name)
        {
            list.push(name);
        }
    }
    (
        list,
        o.saturating_add(2).saturating_add(n.saturating_mul(4)),
    )
}

/// The capability elements seen (bits).
const HT_CAP: u8 = 1;
const VHT_CAP: u8 = 2;
const HE_CAP: u8 = 4;
const EHT_CAP: u8 = 8;

/// What the elements say, as the plugin's `parse_ies()` kept it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Elements {
    ssid: Option<Vec<u8>>,
    country: Option<String>,
    load: Option<(u16, u8)>,
    caps: u8,
    rsn: Option<Value>,
    ht: Option<(u8, bool)>,
    vht: Option<[u8; 3]>,
    wpa: Option<Value>,
    wps: Option<Map<String, Value>>,
    he_vht: Option<[u8; 3]>,
    he6: Option<[u8; 3]>,
    eht: Option<[u8; 3]>,
}

/// The elements, later ones of a kind over earlier ones.
pub fn parse_ies(list: &[Ie]) -> Elements {
    let mut ie = Elements::default();
    for element in list {
        let d = element.data.as_slice();
        match element.kind {
            0 => ie.ssid = Some(d.to_vec()),
            7 => {
                let cc = sub(d, 0, 2);
                if cc.len() == 2 && cc.iter().all(u8::is_ascii_uppercase) {
                    ie.country = Some(String::from_utf8_lossy(cc).into_owned());
                }
            }
            11 if d.len() >= 3 => ie.load = Some((u16le(d, 0), u8_at(d, 2))),
            45 => ie.caps |= HT_CAP,
            48 => {
                // version, group cipher, pairwise ciphers, AKMs, capabilities
                let (pw, next) = suites(d, 6, OUI_IEEE, cipher);
                let (akms, after) = suites(d, next, OUI_IEEE, akm);
                let caps = if after.saturating_add(2) <= d.len() {
                    u16le(d, after)
                } else {
                    0
                };
                let mfp = if caps & 0x40 != 0 {
                    Some("required")
                } else if caps & 0x80 != 0 {
                    Some("capable")
                } else {
                    None
                };
                ie.rsn = Some(json!({ "ciphers": pw, "akm": akms, "mfp": mfp }));
            }
            61 if d.len() >= 2 => ie.ht = Some((u8_at(d, 1) & 3, u8_at(d, 1) & 4 != 0)),
            191 => ie.caps |= VHT_CAP,
            192 if d.len() >= 3 => ie.vht = Some([u8_at(d, 0), u8_at(d, 1), u8_at(d, 2)]),
            221 => {
                let (oui, kind) = (sub(d, 0, 3), u8_at(d, 3));
                if oui == OUI_MS && kind == 1 {
                    // after OUI and type: version, group cipher, pairwise ciphers, AKMs
                    let (pw, next) = suites(d, 10, OUI_MS, wpa_cipher);
                    let (akms, _) = suites(d, next, OUI_MS, wpa_akm);
                    ie.wpa = Some(json!({ "ciphers": pw, "akm": akms }));
                } else if oui == OUI_MS && kind == 4 {
                    let mut wps = Map::new();
                    let mut at = 4_usize;
                    while at.saturating_add(4) <= d.len() {
                        let (attr, len) =
                            (u16be(d, at), usize::from(u16be(d, at.saturating_add(2))));
                        if let Some(name) = wps_attr(attr) {
                            let value = text(sub(d, at.saturating_add(4), len));
                            let value = trim(&value);
                            if !value.is_empty() {
                                let _: Option<Value> =
                                    wps.insert(name.to_owned(), Value::String(value.to_owned()));
                            }
                        }
                        at = at.saturating_add(4).saturating_add(len);
                    }
                    if !wps.is_empty() {
                        ie.wps = Some(wps);
                    }
                }
            }
            255 => extension(&mut ie, d),
            _ => {}
        }
    }
    ie
}

/// An extension element: its own id first.
fn extension(ie: &mut Elements, d: &[u8]) {
    match u8_at(d, 0) {
        35 => ie.caps |= HE_CAP,
        108 => ie.caps |= EHT_CAP,
        36 if d.len() >= 7 => {
            // HE Operation: 3 bytes of parameters, BSS colour, basic HE-MCS,
            // then what the parameters say is there
            let params = u32::from(u8_at(d, 1))
                | (u32::from(u8_at(d, 2)) << 8)
                | (u32::from(u8_at(d, 3)) << 16);
            let mut o = 7_usize;
            if params & (1 << 14) != 0 {
                ie.he_vht = Some([
                    u8_at(d, o),
                    u8_at(d, o.saturating_add(1)),
                    u8_at(d, o.saturating_add(2)),
                ]);
                o = o.saturating_add(3);
            }
            if params & (1 << 15) != 0 {
                o = o.saturating_add(1);
            }
            if params & (1 << 17) != 0 && o.saturating_add(4) <= d.len() {
                ie.he6 = Some([
                    u8_at(d, o.saturating_add(1)) & 3,
                    u8_at(d, o.saturating_add(2)),
                    u8_at(d, o.saturating_add(3)),
                ]);
            }
        }
        // EHT Operation: parameters, basic EHT-MCS (4), then the channel if present
        106 if d.len() >= 6 && u8_at(d, 1) & 1 != 0 && d.len() >= 9 => {
            ie.eht = Some([u8_at(d, 6) & 7, u8_at(d, 7), u8_at(d, 8)]);
        }
        _ => {}
    }
}

/// The whole channel: its width and centre (MHz), from the operation
/// elements; only the primary when they don't fit it.
pub fn span(mhz: i64, band: &str, ie: &Elements) -> (i64, i64) {
    let (mut width, mut center) = (20_i64, mhz);
    if let Some((secondary, true)) = ie.ht
        && (secondary == 1 || secondary == 3)
    {
        width = 40;
        center = if secondary == 1 {
            mhz.saturating_add(10)
        } else {
            mhz.saturating_sub(10)
        };
    }
    let vht = ie.vht.or(ie.he_vht);
    if band == "5g"
        && let Some([w, seg0, seg1]) = vht
        && w >= 1
        && seg0 != 0
    {
        let (s0, s1) = (i64::from(seg0), i64::from(seg1));
        if w == 1 && seg1 == 0 {
            width = 80;
            center = mhz_of(band, s0);
        } else if w == 1 && s1.abs_diff(s0) == 8 {
            width = 160;
            center = mhz_of(band, s1);
        } else if w == 2 {
            width = 160;
            center = mhz_of(band, s0);
        } else {
            // 80+80: the part with the primary channel
            width = 80;
            center = mhz_of(band, s0);
        }
    }
    if band == "6g"
        && let Some([w, ccfs0, ccfs1]) = ie.he6
    {
        width = [20, 40, 80, 160].get(usize::from(w)).copied().unwrap_or(20);
        let (c0, c1) = (i64::from(ccfs0), i64::from(ccfs1));
        let seg = if width == 160 && ccfs1 != 0 && c1.abs_diff(c0) == 8 {
            c1
        } else {
            c0
        };
        center = mhz_of(band, seg);
    }
    if let Some([w, ccfs0, ccfs1]) = ie.eht
        && let Some(eht) = [20_i64, 40, 80, 160, 320].get(usize::from(w)).copied()
        && eht > width
    {
        width = eht;
        center = mhz_of(band, i64::from(if eht >= 160 { ccfs1 } else { ccfs0 }));
    }
    if center.abs_diff(mhz) > width.wrapping_div(2).unsigned_abs() {
        return (20, mhz);
    }
    (width, center)
}

/// The newest standard the elements claim.
pub fn standard(band: &str, ie: &Elements) -> &'static str {
    if ie.caps & EHT_CAP != 0 {
        "be"
    } else if ie.caps & HE_CAP != 0 {
        "ax"
    } else if band != "2g" && ie.caps & VHT_CAP != 0 {
        // on 2.4 GHz a VHT element is a vendor extension, not Wi-Fi 5
        "ac"
    } else if ie.caps & HT_CAP != 0 {
        "n"
    } else {
        "legacy"
    }
}

/// The page's record of a network a radio (`phy`) heard; `None` outside
/// the bands MilkFlint knows.
pub fn network(bss: &Bss, phy: &str) -> Option<Value> {
    let ie = parse_ies(
        bss.information_elements
            .as_ref()
            .or(bss.beacon_ies.as_ref())
            .map_or(&[][..], Vec::as_slice),
    );
    let mhz = bss.frequency?;
    let band = band_of(mhz)?;
    let hidden = ie.ssid.as_ref().is_none_or(|s| s.iter().all(|b| *b == 0));
    let mhz = i64::from(mhz);
    let (width, center) = span(mhz, band, &ie);
    let load = ie
        .load
        .map(|(stations, util)| (stations, f64::from(util) / 255.0));
    Some(json!({
        "bssid": bss.bssid.map(format_mac),
        "ssid": if hidden { None } else { ie.ssid.as_deref().map(text) },
        "mhz": mhz,
        "band": band,
        "channel": channel_of(mhz),
        "width": width,
        "center": center,
        "signal": bss.signal_mbm.map(|s| s / 100),
        "seen_ms": bss.seen_ms_ago,
        "beacon_interval": bss.beacon_interval,
        "standard": standard(band, &ie),
        "security": {
            // the capability field's Privacy bit, with no WPA or RSN: WEP
            "privacy": bss.capability.unwrap_or(0) & 0x10 != 0,
            "wpa": ie.wpa,
            "rsn": ie.rsn,
        },
        "stations": load.map(|l| l.0),
        "utilization": load.map(|l| l.1),
        "country": ie.country,
        "wps": ie.wps,
        "radio": phy,
    }))
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use std::slice;

    use super::*;
    use milkflint_core::{b64, ucjson};
    use milkflint_sys::nl80211::parse_mac;
    use proptest::prelude::*;

    /// The networks a test nl80211 fixture hears, from
    /// `wifi-scan.sh` hears (exported with their elements as base64), and
    /// what main's `wifi-scan` wrote for them (`tests/data/README.md`).
    const BSS: &str = include_str!("../../tests/data/wifi-scan-bss.json");
    const UCODE: &str = include_str!("../../tests/data/wifi-scan-ucode.json");

    fn fixture() -> Vec<Bss> {
        let v: Value = serde_json::from_str(BSS).unwrap();
        v.as_array()
            .unwrap()
            .iter()
            .map(|b| Bss {
                bssid: b["bssid"].as_str().and_then(parse_mac),
                frequency: b["frequency"].as_u64().and_then(|f| u32::try_from(f).ok()),
                signal_mbm: b["signal_mbm"].as_i64().and_then(|s| i32::try_from(s).ok()),
                capability: b["capability"].as_u64().and_then(|c| u16::try_from(c).ok()),
                information_elements: Some(
                    b["information_elements"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|e| Ie {
                            kind: u8::try_from(e["type"].as_u64().unwrap()).unwrap(),
                            data: b64::decode(e["data"].as_str().unwrap()).unwrap(),
                        })
                        .collect(),
                ),
                ..Bss::default()
            })
            .collect()
    }

    #[test]
    fn every_network_as_main_wrote_it() {
        let want: Value = serde_json::from_str(UCODE).unwrap();
        let want = want["networks"].as_array().unwrap();
        // the fixture's last is the router's own AP, left out by the service
        let got: Vec<Value> = fixture()
            .iter()
            .filter_map(|b| network(b, "phy0"))
            .collect();
        let got: Vec<&Value> = got
            .iter()
            .filter(|n| n["bssid"] != "02:00:00:00:ee:00")
            .collect();
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(want) {
            // byte for byte as ucode's %J
            assert_eq!(ucjson::to_string(g), ucjson::to_string(w), "{}", w["bssid"]);
        }
    }

    fn ie(kind: u8, data: &[u8]) -> Ie {
        Ie {
            kind,
            data: data.to_vec(),
        }
    }

    /// An RSN element with these pairwise ciphers, AKMs and capabilities.
    fn rsn(ciphers: &[u8], akms: &[u8], caps: u16) -> Ie {
        let suites = |types: &[u8]| {
            let mut out = u16::try_from(types.len()).unwrap().to_le_bytes().to_vec();
            for t in types {
                out.extend_from_slice(&OUI_IEEE);
                out.push(*t);
            }
            out
        };
        let mut data = vec![1, 0, 0, 0x0f, 0xac, 4];
        data.extend(suites(ciphers));
        data.extend(suites(akms));
        data.extend(caps.to_le_bytes());
        ie(48, &data)
    }

    #[test]
    fn security_by_name() {
        let every: Vec<u8> = (0..30).collect();
        let suites = parse_ies(&[rsn(&every, &every, 0x80)]).rsn.unwrap();
        assert_eq!(
            suites,
            json!({
                "ciphers": ["wep40", "tkip", "ccmp", "wep104", "gcmp", "gcmp256", "ccmp256"],
                "akm": ["eap", "psk", "ft-eap", "ft-psk", "eap-sha256", "psk-sha256", "sae", "ft-sae", "eap-suite-b",
                        "eap-suite-b-192", "owe", "sae-ext", "ft-sae-ext"],
                "mfp": "capable",
            })
        );
        let mfp = |caps| parse_ies(&[rsn(&[4], &[2, 2], caps)]).rsn.unwrap();
        assert_eq!(mfp(0xc0)["mfp"], "required");
        assert_eq!(
            mfp(0),
            json!({ "ciphers": ["ccmp"], "akm": ["psk"], "mfp": null })
        );
        // the first WPA: Microsoft's numbers
        let mut wpa = vec![0, 0x50, 0xf2, 1, 1, 0, 0, 0x50, 0xf2, 2];
        for list in [[2_u8, 4], [1, 2]] {
            wpa.extend([2, 0]);
            for t in list {
                wpa.extend([0, 0x50, 0xf2, t]);
            }
        }
        assert_eq!(
            parse_ies(&[ie(221, &wpa)]).wpa,
            Some(json!({ "ciphers": ["tkip", "ccmp"], "akm": ["eap", "psk"] }))
        );
        // a type nobody knows, and the element cut short after it
        let odd = [
            0, 0x50, 0xf2, 1, 1, 0, 0, 0x50, 0xf2, 2, 1, 0, 0, 0x50, 0xf2, 9, 1, 0, 0, 0x50, 0xf2,
            9,
        ];
        assert_eq!(
            parse_ies(&[ie(221, &odd)]).wpa,
            Some(json!({ "ciphers": [], "akm": [] }))
        );
        // its other elements say nothing here
        assert_eq!(
            parse_ies(&[ie(221, &[0, 0x50, 0xf2, 2])]),
            Elements::default()
        );
    }

    #[test]
    fn what_a_device_says_it_is() {
        let mut wps = vec![0, 0x50, 0xf2, 4];
        for (attr, value) in [
            (4113_u16, "Box"),
            (4129, "Acme"),
            (4131, "Router"),
            (4132, " "),
            (4166, "not shown"),
        ] {
            wps.extend(attr.to_be_bytes());
            wps.extend(u16::try_from(value.len()).unwrap().to_be_bytes());
            wps.extend(value.as_bytes());
        }
        let said = parse_ies(&[ie(221, &wps)]).wps.map(Value::Object);
        assert_eq!(
            said,
            Some(json!({ "name": "Box", "manufacturer": "Acme", "model": "Router" }))
        );
    }

    #[test]
    fn channels_and_bands() {
        for (mhz, band, channel) in [
            (2412, "2g", 1),
            (2484, "2g", 14),
            (5180, "5g", 36),
            (5935, "6g", 2),
            (5955, "6g", 1),
        ] {
            assert_eq!(band_of(mhz), Some(band));
            assert_eq!(channel_of(i64::from(mhz)), channel);
            assert_eq!(mhz_of(band, channel), i64::from(mhz));
        }
        assert_eq!(band_of(60_480), None);
        let widths = [0, 1, 2, 3, 4, 5, 13, 6].map(|w| chan_width(Some(w)));
        let mhz = [20, 20, 40, 80, 160, 160, 320].map(Some);
        assert_eq!(widths, [mhz.as_slice(), &[None]].concat().as_slice());
        assert_eq!(chan_width(None), None);
    }

    #[test]
    fn the_whole_channel() {
        let ht = |above: bool| ie(61, &[36, if above { 5 } else { 7 }]);
        let vht = |w: u8, seg0: u8, seg1: u8| ie(192, &[w, seg0, seg1]);
        let he = |params: [u8; 3], rest: &[u8]| {
            let mut d = vec![36, params[0], params[1], params[2], 0, 0, 0];
            d.extend_from_slice(rest);
            ie(255, &d)
        };
        let eht = |w: u8, seg0: u8, seg1: u8| ie(255, &[106, 1, 0, 0, 0, 0, w, seg0, seg1]);
        for (what, mhz, elements, want) in [
            ("nothing said", 5180, vec![], (20, 5180)),
            ("40 MHz up", 5180, vec![ht(true)], (40, 5190)),
            ("40 MHz down", 5200, vec![ht(false)], (40, 5190)),
            ("80", 5180, vec![ht(true), vht(1, 42, 0)], (80, 5210)),
            ("160", 5180, vec![vht(1, 42, 50)], (160, 5250)),
            ("160, the old way", 5180, vec![vht(2, 50, 0)], (160, 5250)),
            ("80+80", 5180, vec![vht(1, 42, 155)], (80, 5210)),
            (
                "a centre too far away",
                5180,
                vec![vht(1, 155, 0)],
                (20, 5180),
            ),
            // Wi-Fi 6 may carry the VHT part
            (
                "VHT in HE",
                5180,
                vec![he([0, 0x40, 0], &[1, 42, 0])],
                (80, 5210),
            ),
            (
                "6 GHz, 80",
                5955,
                vec![he([0, 0, 2], &[1, 2, 7, 0])],
                (80, 5985),
            ),
            (
                "6 GHz, 160 after a co-hosted BSS",
                5955,
                vec![he([0, 0x80, 2], &[9, 1, 3, 7, 15])],
                (160, 6025),
            ),
            ("Wi-Fi 7, 320", 5955, vec![eht(4, 15, 31)], (320, 6105)),
            (
                "Wi-Fi 7, no wider",
                5180,
                vec![vht(1, 42, 50), eht(2, 42, 0)],
                (160, 5250),
            ),
        ] {
            let band = band_of(u32::try_from(mhz).unwrap()).unwrap();
            assert_eq!(span(mhz, band, &parse_ies(&elements)), want, "{what}");
        }
    }

    #[test]
    fn an_element_cut_short_says_nothing() {
        for short in [ie(11, &[1, 0]), ie(61, &[36]), ie(192, &[1, 42])] {
            assert_eq!(parse_ies(slice::from_ref(&short)), Elements::default());
        }
    }

    #[test]
    fn the_newest_standard() {
        let (n, ac) = (ie(45, &[]), ie(191, &[]));
        let (ax, be) = (ie(255, &[35]), ie(255, &[108]));
        let of = |band: &str, list: &[&Ie]| {
            let list: Vec<Ie> = list.iter().map(|e| (*e).clone()).collect();
            standard(band, &parse_ies(&list))
        };
        assert_eq!(of("5g", &[]), "legacy");
        assert_eq!(of("5g", &[&n]), "n");
        assert_eq!(of("5g", &[&n, &ac]), "ac");
        // on 2.4 GHz that's a vendor's extension
        assert_eq!(of("2g", &[&n, &ac]), "n");
        assert_eq!(of("5g", &[&n, &ac, &ax]), "ax");
        assert_eq!(of("5g", &[&ax, &be]), "be");
    }

    #[test]
    fn utf8_mended() {
        assert_eq!(text(b"Caf\xc3\xa9 \xf0\x9f\x8d\xb5"), "Café 🍵");
        assert_eq!(text("居間".as_bytes()), "居間");
        assert_eq!(text(b"x\x01\ny\x7f"), "xy");
        assert_eq!(
            text(b"a\xed\xa0\x80b"),
            "a\u{fffd}\u{fffd}\u{fffd}b",
            "a surrogate"
        );
        assert_eq!(
            text(b"\xe0\x80\x80"),
            "\u{fffd}\u{fffd}\u{fffd}",
            "overlong"
        );
    }

    proptest! {
        #[test]
        fn any_elements_never_panic(list in prop::collection::vec((any::<u8>(), prop::collection::vec(any::<u8>(), 0..40)), 0..12), mhz in 0_u32..8000) {
            let ies: Vec<Ie> = list.into_iter().map(|(kind, data)| Ie { kind, data }).collect();
            let bss = Bss { frequency: Some(mhz), information_elements: Some(ies), ..Bss::default() };
            let _ = network(&bss, "phy0");
        }

        #[test]
        fn text_is_always_valid(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
            let _ = text(&bytes);
        }
    }
}
