//! What a loop has failed at and not managed since, so that something that
//! keeps failing is logged once.

use std::collections::BTreeMap;

/// How each thing tried failed last.
#[derive(Debug)]
pub struct Failing<K>(BTreeMap<K, String>);

impl<K: Ord> Failing<K> {
    pub const fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// Notes that `what` failed, and `how`. Whether that's news: it had
    /// worked before, or failed another way.
    pub fn news(&mut self, what: K, how: String) -> bool {
        if self.0.get(&what) == Some(&how) {
            return false;
        }
        drop(self.0.insert(what, how));
        true
    }

    pub fn worked(&mut self, what: &K) {
        drop(self.0.remove(what));
    }

    pub fn all_worked(&mut self) {
        self.0.clear();
    }

    /// Forgets what isn't tried any more: all but what `still` says yes to.
    pub fn retain(&mut self, still: impl Fn(&K) -> bool) {
        self.0.retain(|what, _| still(what));
    }
}

impl<K: Ord> Default for Failing<K> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_once_until_it_worked_or_fails_another_way() {
        let mut failing = Failing::new();
        let mut news = |what, how: &str| failing.news(what, how.to_owned());
        assert!(news("a", "gone"));
        assert!(!news("a", "gone"));
        assert!(news("b", "gone"));
        assert!(news("a", "full"));
        assert!(news("a", "gone"));
        failing.worked(&"a");
        assert!(failing.news("a", "gone".to_owned()));
        assert!(!failing.news("b", "gone".to_owned()));
        failing.all_worked();
        assert!(failing.news("b", "gone".to_owned()));
        assert!(failing.news("a", "gone".to_owned()));
        failing.retain(|what| *what == "a");
        assert!(!failing.news("a", "gone".to_owned()));
        assert!(failing.news("b", "gone".to_owned()));
    }
}
