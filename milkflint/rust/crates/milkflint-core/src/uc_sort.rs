//! ucode's `sort(list, fn)`, element for element.
//!
//! ucode sorts with musl's `qsort_r`, a smoothsort (Leonardo heaps), which
//! isn't stable. Where a list has equal keys (bytes of 0, the same rate), the
//! order they come out in is smoothsort's, and the pages show it. It also
//! takes a comparison that contradicts itself, as ucode's can (NaN), where
//! Rust's own sorts may panic. This is musl 1.2.5's `src/stdlib/qsort.c` (MIT;
//! smoothsort by Valentin Ochs, integrated by Rich Felker) in element units on
//! a slice. `tests/data/` holds tie orders musl itself produced, which the
//! tests check against.
//!
//! The original's notice:
//!
//! > Copyright (C) 2011 by Valentin Ochs
//! >
//! > Permission is hereby granted, free of charge, to any person obtaining a
//! > copy of this software and associated documentation files (the
//! > "Software"), to deal in the Software without restriction, including
//! > without limitation the rights to use, copy, modify, merge, publish,
//! > distribute, sublicense, and/or sell copies of the Software, and to
//! > permit persons to whom the Software is furnished to do so, subject to
//! > the following conditions:
//! >
//! > The above copyright notice and this permission notice shall be included
//! > in all copies or substantial portions of the Software.
//! >
//! > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
//! > OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
//! > MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
//! > IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
//! > CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
//! > TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
//! > SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

use std::cmp::Ordering;

/// The Leonardo numbers musl keeps.
const LP_LEN: usize = 96;

/// How far the next tree is: the lowest bit set in `p` (one bit a tree, by
/// its order), its low bit (always set) left out. musl keeps `p` in 128 bits,
/// which a list of over 10^13 elements would need.
const fn pntz(p: u64) -> u32 {
    (p & !1).trailing_zeros()
}

struct Sorter<'a, T, F> {
    v: &'a mut [T],
    cmp: F,
    lp: [usize; LP_LEN],
    /// The elements a value moves down through (musl's `ar`).
    path: Vec<usize>,
}

impl<T, F: FnMut(&T, &T) -> Ordering> Sorter<'_, T, F> {
    fn cmp_at(&mut self, a: usize, b: usize) -> Ordering {
        let both = self.v.get(a).zip(self.v.get(b));
        both.map_or(Ordering::Equal, |(x, y)| (self.cmp)(x, y))
    }

    fn lp(&self, i: usize) -> usize {
        self.lp.get(i).copied().unwrap_or(usize::MAX)
    }

    /// musl's `cycle`: the path's second value moves to its first place, …,
    /// and the first one to its last.
    fn cycle(&mut self) {
        for (&a, &b) in self.path.iter().zip(self.path.iter().skip(1)) {
            self.v.swap(a, b);
        }
    }

    fn sift(&mut self, top: usize, mut pshift: usize) {
        let mut head = top;
        self.path.clear();
        self.path.push(top);
        while pshift > 1 {
            let rt = head.wrapping_sub(1);
            let lf = rt.wrapping_sub(self.lp(pshift.saturating_sub(2)));
            if self.cmp_at(top, lf).is_ge() && self.cmp_at(top, rt).is_ge() {
                break;
            }
            let orders;
            (head, orders) = if self.cmp_at(lf, rt).is_ge() {
                (lf, 1)
            } else {
                (rt, 2)
            };
            self.path.push(head);
            pshift = pshift.saturating_sub(orders);
        }
        self.cycle();
    }

    fn trinkle(&mut self, top: usize, mut p: u64, mut pshift: usize, mut trusty: bool) {
        let mut head = top;
        self.path.clear();
        self.path.push(top);
        while p != 1 {
            let stepson = head.wrapping_sub(self.lp(pshift));
            if self.cmp_at(stepson, top).is_le() {
                break;
            }
            if !trusty && pshift > 1 {
                let rt = head.wrapping_sub(1);
                let lf = rt.wrapping_sub(self.lp(pshift.saturating_sub(2)));
                if self.cmp_at(rt, stepson).is_ge() || self.cmp_at(lf, stepson).is_ge() {
                    break;
                }
            }
            self.path.push(stepson);
            head = stepson;
            let trail = pntz(p);
            p = p.unbounded_shr(trail);
            pshift = pshift.saturating_add(usize::try_from(trail).unwrap_or(0));
            trusty = false;
        }
        if !trusty {
            self.cycle();
            self.sift(head, pshift);
        }
    }

    fn run(&mut self) {
        let nel = self.v.len();
        if nel == 0 {
            return;
        }
        let mut head = 0_usize;
        let high = nel.saturating_sub(1);
        // Leonardo numbers, in elements
        self.lp[0] = 1;
        self.lp[1] = 1;
        let mut prev = (1_usize, 1_usize);
        for slot in self.lp.iter_mut().skip(2) {
            let next = prev.0.saturating_add(prev.1).saturating_add(1);
            *slot = next;
            prev = (prev.1, next);
            if next >= nel {
                break;
            }
        }
        let mut p = 1_u64;
        let mut pshift = 1_usize;
        while head < high {
            if p & 3 == 3 {
                self.sift(head, pshift);
                p = p.unbounded_shr(2);
                pshift = pshift.saturating_add(2);
            } else {
                if self.lp(pshift.saturating_sub(1)) >= high.saturating_sub(head) {
                    self.trinkle(head, p, pshift, false);
                } else {
                    self.sift(head, pshift);
                }
                if pshift == 1 {
                    p = p.unbounded_shl(1);
                    pshift = 0;
                } else {
                    p = p.unbounded_shl(u32::try_from(pshift.saturating_sub(1)).unwrap_or(0));
                    pshift = 1;
                }
            }
            p |= 1;
            head = head.saturating_add(1);
        }
        self.trinkle(head, p, pshift, false);
        while pshift != 1 || p != 1 {
            if pshift <= 1 {
                let trail = pntz(p);
                p = p.unbounded_shr(trail);
                pshift = pshift.saturating_add(usize::try_from(trail).unwrap_or(0));
            } else {
                p = p.unbounded_shl(2);
                pshift = pshift.saturating_sub(2);
                p ^= 7;
                p = p.unbounded_shr(1);
                let at = head.wrapping_sub(self.lp(pshift)).wrapping_sub(1);
                self.trinkle(at, p, pshift.saturating_add(1), true);
                p = p.unbounded_shl(1) | 1;
                self.trinkle(head.wrapping_sub(1), p, pshift, true);
            }
            head = head.wrapping_sub(1);
        }
    }
}

/// Sorts `v` as ucode's `sort(v, fn)` does: `cmp` is the function's sign.
pub fn sort_by<T, F: FnMut(&T, &T) -> Ordering>(v: &mut [T], cmp: F) {
    Sorter {
        v,
        cmp,
        lp: [0; LP_LEN],
        path: Vec::new(),
    }
    .run();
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

    /// Checks lines of `n key… | id…`: the ids in the order musl's
    /// `qsort_r` left them when sorting by key, highest first (the C
    /// harness that wrote them is described in `tests/data/README.md`).
    fn check_cases(text: &str) -> usize {
        let mut checked = 0;
        for line in text.lines() {
            let (input, want) = line.split_once(" |").expect("a | in every line");
            let mut words = input.split(' ');
            let n: usize = words.next().and_then(|w| w.parse().ok()).expect("n");
            let mut v: Vec<(i32, usize)> =
                words.map(|w| w.parse().expect("key")).zip(0..).collect();
            assert_eq!(v.len(), n);
            sort_by(&mut v, |a, b| b.0.cmp(&a.0));
            let got: Vec<usize> = v.iter().map(|e| e.1).collect();
            let want: Vec<usize> = want
                .split_whitespace()
                .map(|w| w.parse().expect("id"))
                .collect();
            assert_eq!(got, want, "n = {n}");
            checked += 1;
        }
        checked
    }

    #[test]
    fn ties_come_out_as_musl_leaves_them() {
        let cases = include_str!("../tests/data/musl-qsort-ties.txt");
        assert_eq!(check_cases(cases), 80);
    }

    /// More cases from the same harness, from files too big to keep:
    /// `MUSL_SORT_CASES=a.txt:b.txt cargo nextest run --run-ignored all`.
    #[test]
    #[ignore = "needs MUSL_SORT_CASES"]
    fn ties_in_bigger_lists() {
        let files = std::env::var("MUSL_SORT_CASES").expect("MUSL_SORT_CASES");
        for file in files.split(':') {
            let text = std::fs::read_to_string(file).expect("cases file");
            assert!(check_cases(&text) > 0);
        }
    }

    proptest! {
        #[test]
        fn sorts_like_any_sort(mut v in prop::collection::vec(any::<i32>(), 0..400)) {
            let mut want = v.clone();
            want.sort_unstable();
            sort_by(&mut v, Ord::cmp);
            prop_assert_eq!(v, want);
        }

        #[test]
        fn keeps_every_element(v in prop::collection::vec((0..4_u8, any::<u16>()), 0..300)) {
            let mut sorted = v.clone();
            sort_by(&mut sorted, |a, b| b.0.cmp(&a.0));
            prop_assert!(sorted.windows(2).all(|w| w[0].0 >= w[1].0));
            let mut a = sorted.clone();
            let mut b = v;
            a.sort_unstable();
            b.sort_unstable();
            prop_assert_eq!(a, b);
        }

        #[test]
        fn a_comparison_that_contradicts_itself_loses_nothing(
            v in prop::collection::vec(any::<u16>(), 0..300),
            mut says in any::<u64>(),
        ) {
            let mut sorted = v.clone();
            sort_by(&mut sorted, |_, _| {
                says = says.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                (says >> 62).cmp(&1)
            });
            let mut want = v;
            sorted.sort_unstable();
            want.sort_unstable();
            prop_assert_eq!(sorted, want);
        }
    }
}
