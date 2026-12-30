//! What `umbim` writes: `  key: 0000 - value` lines on stdout, and the PIN's
//! state on stderr.

use super::model::{Generation, Reading, Sim, carrier_name};

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        line.trim_start()
            .strip_prefix(key)?
            .strip_prefix(':')
            .map(str::trim)
    })
}

/// `0003 - home`'s number.
fn code(value: &str) -> Option<u32> {
    u32::from_str_radix(value.split_whitespace().next()?, 16).ok()
}

/// `pinstate`'s stderr. A lock other than the SIM's PIN or PUK (a network or
/// device lock) reads as unknown: the saved PIN isn't for it.
pub fn sim(stderr: &str) -> Sim {
    if stderr.lines().any(|l| l.trim() == "Pin Unlocked") {
        return Sim::Ready;
    }
    let kind = field(stderr, "required pin").and_then(|v| v.split_once(" - "));
    match kind.map(|(_, name)| name) {
        Some("pin1") => Sim::Pin {
            tries: field(stderr, "remaining attempts").and_then(|v| v.parse().ok()),
        },
        Some("puk1") => Sim::Puk,
        _ => Sim::Unknown,
    }
}

/// `subscriber`: whether the modem has no SIM.
pub fn sim_missing(stdout: &str) -> bool {
    field(stdout, "readystate").and_then(code) == Some(2)
}

/// `registration`: the network's name and kind. MBIM says nothing of the
/// signal through `umbim`.
pub fn registration(stdout: &str, reading: &mut Reading) {
    // 3 home, 4 roaming, 5 a partner's network
    let state = field(stdout, "registerstate").and_then(code);
    if !matches!(state, Some(3..=5)) {
        return;
    }
    reading.roaming = Some(state == Some(4));
    reading.carrier = field(stdout, "provider_name")
        .filter(|n| *n != "(null)")
        .and_then(carrier_name);
    // a set of bits; 0x40 and 0x80 are 5G (MBIMEx 2.0)
    let classes = field(stdout, "availabledataclasses")
        .and_then(code)
        .unwrap_or_default();
    reading.generation = [
        (0xc0, Generation::G5),
        (0x20, Generation::G4),
        (0x1c, Generation::G3),
        (0x03, Generation::G2),
    ]
    .into_iter()
    .find_map(|(bits, generation)| (classes & bits != 0).then_some(generation));
}
