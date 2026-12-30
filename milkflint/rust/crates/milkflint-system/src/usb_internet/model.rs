//! The rules, without input or output: what a SIM says about its PIN, when
//! the saved PIN may be sent to it, and what its answer means.
//!
//! Three wrong PINs lock a SIM until its PUK is typed, so the PIN is sent only
//! when [`decide`] says so, and what came of each send is kept: one the SIM
//! didn't take is never sent again by itself.

use milkflint_core::SecretString;

/// The SIM's PIN, as the modem tells it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sim {
    /// Unlocked, or without a PIN.
    Ready,
    /// It wants its PIN; `tries` are left before it locks, where the modem says.
    Pin { tries: Option<u8> },
    /// Locked: only its PUK opens it.
    Puk,
    /// No SIM in the modem.
    Missing,
    /// The modem doesn't say (yet).
    #[default]
    Unknown,
}

/// What became of the saved PIN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Entered, not sent yet.
    Untried,
    /// Sent, with no word that it was taken: written down before the send, so
    /// a power cut in the middle of one counts.
    Sent,
    /// The SIM took it: sent again the next time the SIM asks.
    Accepted,
    /// The SIM counted it as wrong.
    Refused,
}

impl Verdict {
    const ALL: [Self; 4] = [Self::Untried, Self::Sent, Self::Accepted, Self::Refused];

    const fn word(self) -> &'static str {
        match self {
            Self::Untried => "untried",
            Self::Sent => "sent",
            Self::Accepted => "accepted",
            Self::Refused => "refused",
        }
    }
}

/// The PIN as kept on the router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub pin: SecretString,
    pub verdict: Verdict,
}

impl Saved {
    /// From its file's two lines; `None` for anything else, so a damaged file
    /// sends nothing.
    pub fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let word = lines.next()?;
        let pin = lines.next()?;
        let verdict = Verdict::ALL.into_iter().find(|v| v.word() == word)?;
        (valid_pin(pin) && lines.next().is_none()).then(|| Self {
            pin: SecretString::new(pin.to_owned()),
            verdict,
        })
    }

    /// Its file's text.
    pub fn text(&self) -> String {
        format!("{}\n{}\n", self.verdict.word(), self.pin.expose())
    }

    /// A PIN the user typed, over what was saved. The one the SIM counted as
    /// wrong stays refused however often it's typed; one that got no answer
    /// gets another try.
    pub fn entered(old: Option<&Self>, pin: SecretString) -> Self {
        let refused = old.is_some_and(|o| o.verdict == Verdict::Refused && o.pin == pin);
        Self {
            pin,
            verdict: if refused {
                Verdict::Refused
            } else {
                Verdict::Untried
            },
        }
    }
}

/// A SIM PIN: four to eight digits (3GPP TS 31.101).
pub fn valid_pin(pin: &str) -> bool {
    (4..=8).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

/// Why the SIM stays locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    NoPin,
    Refused,
    /// One try left, or the modem doesn't say how many: only when the user
    /// says so.
    LastTry,
}

/// What to do about the SIM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Nothing,
    Send,
    Hold(Hold),
}

/// Whether the saved PIN goes to the SIM now. `confirmed`: the user has just
/// agreed to risk the last try.
pub fn decide(sim: Sim, saved: Option<Verdict>, confirmed: bool) -> Step {
    let Sim::Pin { tries } = sim else {
        return Step::Nothing;
    };
    if tries == Some(0) {
        return Step::Nothing;
    }
    match saved {
        None => Step::Hold(Hold::NoPin),
        Some(Verdict::Sent | Verdict::Refused) => Step::Hold(Hold::Refused),
        Some(Verdict::Untried | Verdict::Accepted) => {
            if confirmed || tries.is_some_and(|t| t >= 2) {
                Step::Send
            } else {
                Step::Hold(Hold::LastTry)
            }
        }
    }
}

/// What the SIM's state after a send says of the PIN, given what it was before.
pub const fn verdict(before: Sim, after: Sim) -> Verdict {
    match (before, after) {
        (_, Sim::Ready) => Verdict::Accepted,
        (_, Sim::Puk) => Verdict::Refused,
        (Sim::Pin { tries: Some(b) }, Sim::Pin { tries: Some(a) }) if a < b => Verdict::Refused,
        _ => Verdict::Sent,
    }
}

/// The mobile network in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Generation {
    G2,
    G3,
    G4,
    G5,
}

/// What a modem says of its connection. `None`: it doesn't say.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    pub carrier: Option<String>,
    pub generation: Option<Generation>,
    /// The LTE band.
    pub band: Option<u16>,
    pub roaming: Option<bool>,
    /// dBm, dB and dB.
    pub rsrp: Option<i32>,
    pub rsrq: Option<i32>,
    pub sinr: Option<f64>,
}

/// A network's name as the modem has it: trimmed, short, without control
/// characters; `None` when nothing is left.
pub fn carrier_name(name: &str) -> Option<String> {
    let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}
