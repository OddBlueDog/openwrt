//! The apps a device can be kept from: which of their domains a name is
//! under.
//!
//! An app is a bit, the same one for as long as the router's catalogue is
//! the same, so what was counted keeps its meaning. A domain that several
//! apps share carries each one's bit. The table holds only the domains of
//! apps somebody is kept from, and is borrowed: a lookup allocates nothing.

use mfdns_index::Domain;

/// One domain, and the apps it belongs to. It covers the names under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppDomain<'a> {
    /// The domain in key form.
    pub domain: &'a [u8],
    /// Its apps.
    pub apps: u64,
}

/// The apps' domains, sorted by their bytes, each once.
#[derive(Clone, Copy, Debug, Default)]
pub struct Apps<'a>(pub &'a [AppDomain<'a>]);

impl Apps<'_> {
    /// The apps `domain` belongs to, by itself or by a domain above it, and
    /// how many labels the longest such domain has.
    pub(crate) fn of(&self, domain: Domain<'_>) -> (u64, u8) {
        let mut found = 0_u64;
        let mut labels = 0_u8;
        if self.0.is_empty() {
            return (found, labels);
        }
        // the suffixes, the shortest first
        for (suffix, count) in domain.suffixes().zip(1_u8..) {
            let at = self
                .0
                .binary_search_by(|rule| rule.domain.cmp(suffix.as_bytes()));
            if let Some(rule) = at.ok().and_then(|at| self.0.get(at)) {
                found |= rule.apps;
                labels = count;
            }
        }
        (found, labels)
    }
}
