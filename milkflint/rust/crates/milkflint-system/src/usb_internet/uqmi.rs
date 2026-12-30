//! What `uqmi -s` writes: one line of JSON for each question, or a quoted
//! error (`"Not supported"`), which reads as nothing here.

use serde_json::Value;

use super::model::{Generation, Reading, Sim, carrier_name};

fn table(text: &str) -> Option<serde_json::Map<String, Value>> {
    match serde_json::from_str(text.trim()) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

fn number(value: Option<&Value>) -> Option<i32> {
    i32::try_from(value?.as_i64()?).ok()
}

fn pin_state(status: &str, tries: Option<u8>) -> Sim {
    match status {
        "verified" | "disabled" => Sim::Ready,
        "not_verified" => Sim::Pin { tries },
        "blocked" | "permanently_blocked" => Sim::Puk,
        _ => Sim::Unknown,
    }
}

fn tries(map: &serde_json::Map<String, Value>) -> Option<u8> {
    u8::try_from(map.get("pin1_verify_tries")?.as_u64()?).ok()
}

/// `--get-pin-status` (the DMS service). `None` when the modem doesn't answer
/// it, and UIM is to be asked.
pub fn dms_sim(text: &str) -> Option<Sim> {
    let map = table(text)?;
    let status = map.get("pin1_status")?.as_str()?;
    Some(pin_state(status, tries(&map)))
}

/// `--uim-get-sim-state`. An empty table is a modem without a SIM.
pub fn uim_sim(text: &str) -> Option<Sim> {
    let map = table(text)?;
    let word = |key: &str| map.get(key).and_then(Value::as_str).unwrap_or_default();
    Some(match word("card_application_state") {
        "" if map.is_empty() => Sim::Missing,
        "puk-required" | "pin1-blocked" => Sim::Puk,
        "pin-required" => Sim::Pin { tries: tries(&map) },
        "ready" => Sim::Ready,
        _ => pin_state(word("pin1_status"), tries(&map)),
    })
}

/// `--get-serving-system`: the network's name, and whether it's abroad.
pub fn serving(text: &str, reading: &mut Reading) {
    let Some(map) = table(text) else { return };
    if map.get("registration").and_then(Value::as_str) != Some("registered") {
        return;
    }
    reading.carrier = map
        .get("plmn_description")
        .and_then(Value::as_str)
        .and_then(carrier_name);
    reading.roaming = map.get("roaming").and_then(Value::as_bool);
}

/// `--get-signal-info`: a table, or with 5G beside LTE (EN-DC) a list of two.
/// The newest network's numbers, filled from the other's.
pub fn signal(text: &str, reading: &mut Reading) {
    let parts = match serde_json::from_str(text.trim()) {
        Ok(Value::Array(parts)) => parts,
        Ok(one @ Value::Object(_)) => vec![one],
        _ => return,
    };
    let mut parts: Vec<(Generation, &Value)> = parts
        .iter()
        .filter_map(|p| {
            let generation = match p.get("type")?.as_str()? {
                "5gnr" => Generation::G5,
                "lte" => Generation::G4,
                "wcdma" | "hdr" | "tdma" => Generation::G3,
                "gsm" | "cdma" => Generation::G2,
                _ => return None,
            };
            Some((generation, p))
        })
        .collect();
    parts.sort_by_key(|(generation, _)| std::cmp::Reverse(*generation));
    reading.generation = parts.first().map(|(generation, _)| *generation);
    let first = |key: &str| parts.iter().find_map(|(_, p)| p.get(key));
    reading.rsrp = number(first("rsrp"));
    reading.rsrq = number(first("rsrq"));
    reading.sinr = first("snr").and_then(Value::as_f64);
}

/// `--get-lte-cphy-ca-info`: the primary cell's LTE band.
pub fn band(text: &str) -> Option<u16> {
    let band = table(text)?.get("primary")?.get("band")?.as_u64()?;
    u16::try_from(band).ok()
}
