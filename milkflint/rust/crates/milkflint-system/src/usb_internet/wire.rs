//! `milkflint.usbinternet`'s arguments and replies.

use milkflint_core::SecretString;
use milkflint_ubus::{ArgType, Policy};
use serde::{Deserialize, Serialize};

/// `connect`.
pub const CONNECT_POLICY: &Policy = &[("pin", ArgType::String), ("confirm", ArgType::Bool)];

/// `connect`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConnectArgs {
    /// A PIN to keep for the SIM; left out, the saved one is used.
    #[serde(default)]
    pub pin: Option<SecretString>,
    /// Send it though the SIM has only one try left.
    #[serde(default)]
    pub confirm: Option<bool>,
}

/// What's on the USB port.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum Kind {
    #[default]
    None,
    Qmi,
    Mbim,
    Phone,
    Iphone,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum SimState {
    Ready,
    Pin,
    Puk,
    Missing,
    #[default]
    Unknown,
}

/// The PIN this router keeps, without the PIN.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum Pin {
    /// None saved.
    #[default]
    Unset,
    Saved,
    /// The SIM didn't take it: it isn't sent again.
    Refused,
    /// The SIM has one try left (or doesn't say): waiting for the user's word.
    LastTry,
    /// The interface has one set in `LuCI`, which netifd sends by itself.
    Luci,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Modem {
    pub sim: SimState,
    /// PIN tries left, while the SIM asks for it.
    pub tries: Option<u8>,
    pub pin: Pin,
    /// netifd is connecting: the modem is left to it.
    pub busy: bool,
    pub carrier: Option<String>,
    /// `2G` to `5G`.
    pub network: Option<String>,
    /// The LTE band.
    pub band: Option<u16>,
    pub roaming: Option<bool>,
    pub rsrp: Option<i32>,
    pub rsrq: Option<i32>,
    pub sinr: Option<f64>,
}

/// `status`'s and `connect`'s reply.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Status {
    pub kind: Kind,
    /// What it calls itself.
    pub name: String,
    /// `/dev/cdc-wdm0`, or a phone's `usb0`.
    pub device: String,
    /// Something else is on the port too, through a hub.
    pub shared: bool,
    /// For a modem only.
    pub modem: Option<Modem>,
}
