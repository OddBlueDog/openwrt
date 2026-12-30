//! `milkflint.ups`'s replies.

use serde::Serialize;

/// What the UPS is read through.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum Source {
    #[default]
    Usb,
    Apcupsd,
    Nut,
}

/// Whether the UPS can be read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum Link {
    /// It was there, or is meant to be, and doesn't answer.
    #[default]
    Lost,
    /// It's there, and speaks a protocol that isn't read here.
    Unsupported,
    Connected,
}

/// What the router runs from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum Power {
    #[default]
    Mains,
    Battery,
    /// On battery, and it's low by the settings or the UPS's own word.
    Low,
}

/// `status`'s reply. `null` is what the UPS doesn't say.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Status {
    pub source: Source,
    pub link: Link,
    /// Its maker and model; empty when none was ever seen.
    pub name: String,
    pub serial: String,
    pub power: Power,
    /// Seconds since `power` last changed (or since the monitor started).
    pub since: u64,
    pub charging: Option<bool>,
    /// The battery wants replacing.
    pub replace: bool,
    pub overload: bool,
    /// Percent.
    pub charge: Option<u8>,
    /// Seconds left on battery.
    pub runtime: Option<u32>,
    /// Percent of what it can carry.
    pub load: Option<u16>,
    pub watts: Option<u32>,
    pub input_volts: Option<f64>,
    pub battery_volts: Option<f64>,
    /// The USB drives were unmounted for a low battery, and aren't back yet.
    pub drives_unmounted: bool,
}

/// A number as the UPS gives it, before anything is made of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Raw {
    /// The collections it's in and what it is, in USB's numbers
    /// (`84.4 84.24 85.66`: the Power Summary's Remaining Capacity).
    pub usage: String,
    pub report: u8,
    pub value: i64,
}

/// `readings`'s reply.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Readings {
    /// Everything in the reports that are read; none through a program.
    pub readings: Vec<Raw>,
}
