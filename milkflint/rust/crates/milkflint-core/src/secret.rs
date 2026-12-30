//! Passwords, keys and tokens: wiped from memory when dropped, never
//! printed (`Debug` says `[REDACTED]`, there is no `Display`).

use std::fmt;

use zeroize::{Zeroize, ZeroizeOnDrop};

/// A secret string.
#[derive(Clone, Default, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SecretString(String);

impl SecretString {
    /// Wraps a secret (the `String` moves in: no copy is left behind).
    pub const fn new(secret: String) -> Self {
        Self(secret)
    }

    /// The secret, for the one place that needs it (a hash, a file of mode
    /// 0600, a child's stdin: never an argument, which `/proc` shows).
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Whether it is empty.
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Its length in bytes.
    pub const fn len(&self) -> usize {
        self.0.len()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl From<String> for SecretString {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl<'de> serde::Deserialize<'de> for SecretString {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d).map(Self)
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
    use super::SecretString;

    #[test]
    fn never_printed() {
        let s = SecretString::new("hunter2".into());
        assert_eq!(format!("{s:?}"), "[REDACTED]");
        assert_eq!(s.expose(), "hunter2");
        assert!((s.len(), s.is_empty()) == (7, false) && SecretString::default().is_empty());
    }

    #[test]
    fn made_from_text_and_json() {
        assert_eq!(SecretString::from("a b".to_owned()).expose(), "a b");
        let read: SecretString = serde_json::from_str("\"a\\u0020b\"").unwrap_or_default();
        assert_eq!(read.expose(), "a b");
        assert!(serde_json::from_str::<SecretString>("7").is_err());
    }
}
