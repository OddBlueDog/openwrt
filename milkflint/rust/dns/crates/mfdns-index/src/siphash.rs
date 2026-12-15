//! SipHash-1-3 (Aumasson and Bernstein), keyed with 128 bits.
//!
//! One compression round a block and three to finish: the variant Rust's
//! own hash maps use. A name's place in the index is this hash under a key
//! that is random and made anew at every build, so nobody outside the
//! router can work out which names fall together.

use core::fmt;

/// The 128-bit key of an index's hash.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SipKey {
    k0: u64,
    k1: u64,
}

impl SipKey {
    /// A key from its two halves. They must come from the system's random
    /// source: a key that can be guessed lets a list or a device pick
    /// names that collide.
    pub const fn new(k0: u64, k1: u64) -> Self {
        Self { k0, k1 }
    }

    /// The two halves, as given to [`SipKey::new`].
    pub const fn halves(self) -> (u64, u64) {
        (self.k0, self.k1)
    }
}

/// Never prints the key: it is a secret, and debug output ends up in logs.
impl fmt::Debug for SipKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SipKey(..)")
    }
}

/// The four words of SipHash's state.
struct State {
    v0: u64,
    v1: u64,
    v2: u64,
    v3: u64,
}

impl State {
    const fn round(&mut self) {
        self.v0 = self.v0.wrapping_add(self.v1);
        self.v1 = self.v1.rotate_left(13);
        self.v1 ^= self.v0;
        self.v0 = self.v0.rotate_left(32);
        self.v2 = self.v2.wrapping_add(self.v3);
        self.v3 = self.v3.rotate_left(16);
        self.v3 ^= self.v2;
        self.v0 = self.v0.wrapping_add(self.v3);
        self.v3 = self.v3.rotate_left(21);
        self.v3 ^= self.v0;
        self.v2 = self.v2.wrapping_add(self.v1);
        self.v1 = self.v1.rotate_left(17);
        self.v1 ^= self.v2;
        self.v2 = self.v2.rotate_left(32);
    }

    /// Takes in one 64-bit block: the "1" of 1-3.
    const fn absorb(&mut self, block: u64) {
        self.v3 ^= block;
        self.round();
        self.v0 ^= block;
    }
}

/// Incremental SipHash-1-3. Only a partial final word survives each update.
pub struct SipHasher13 {
    state: State,
    tail: u64,
    length: usize,
}

impl fmt::Debug for SipHasher13 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SipHasher13(..)")
    }
}

impl SipHasher13 {
    /// Start a hash under the file's key.
    pub const fn new(key: SipKey) -> Self {
        Self {
            state: State {
                v0: key.k0 ^ 0x736f_6d65_7073_6575,
                v1: key.k1 ^ 0x646f_7261_6e64_6f6d,
                v2: key.k0 ^ 0x6c79_6765_6e65_7261,
                v3: key.k1 ^ 0x7465_6462_7974_6573,
            },
            tail: 0,
            length: 0,
        }
    }

    /// Append a piece of any length, including an empty one.
    #[inline]
    pub fn update(&mut self, mut data: &[u8]) {
        let used = self.length % 8;
        self.length = self.length.wrapping_add(data.len());
        if used != 0 {
            for shift in used..8 {
                let Some((&byte, rest)) = data.split_first() else {
                    return;
                };
                self.tail |= u64::from(byte) << (shift << 3);
                data = rest;
            }
            self.state.absorb(self.tail);
        }
        let (blocks, tail) = data.as_chunks::<8>();
        for block in blocks {
            self.state.absorb(u64::from_le_bytes(*block));
        }
        let mut last = [0_u8; 8];
        for (to, from) in last.iter_mut().zip(tail) {
            *to = *from;
        }
        self.tail = u64::from_le_bytes(last);
    }

    /// Mix the low octet of the length and complete the three final rounds.
    pub fn finish(self) -> u64 {
        let mut state = self.state;
        let length = u64::try_from(self.length).unwrap_or(u64::MAX);
        state.absorb(self.tail | length.wrapping_shl(56));
        state.v2 ^= 0xff;
        state.round();
        state.round();
        state.round();
        state.v0 ^ state.v1 ^ state.v2 ^ state.v3
    }
}

/// SipHash-1-3 of `data` under `key`.
pub fn siphash13(key: SipKey, data: &[u8]) -> u64 {
    let mut hash = SipHasher13::new(key);
    hash.update(data);
    hash.finish()
}

#[cfg(test)]
mod tests {
    use core::hash::Hasher;
    use std::format;
    use std::vec::Vec;

    use proptest::prelude::*;
    use siphasher::sip::SipHasher13;

    use super::*;

    /// The 64 vectors of the Rust standard library's own SipHash-1-3 tests
    /// (`library/coretests/tests/hash/sip.rs`): key 00 01 .. 0f, and as
    /// input the first 0, 1, .. 63 octets of 00 01 02 ..
    const VECTORS: [u64; 64] = [
        0xabac_0158_050f_c4dc,
        0xc9f4_9bf3_7d57_ca93,
        0x82cb_9b02_4dc7_d44d,
        0x8bf8_0ab8_e7dd_f7fb,
        0xcf75_5760_88d3_8328,
        0xdef9_d52f_4953_3b67,
        0xc50d_2b50_c59f_22a7,
        0xd392_7d98_9bb1_1140,
        0x3690_9511_8d29_9a8e,
        0x25a4_8eb3_6c06_3de4,
        0x79de_85ee_92ff_097f,
        0x70c1_18c1_f94d_c352,
        0x78a3_84b1_57b4_d9a2,
        0x306f_760c_1229_ffa7,
        0x605a_a111_c0f9_5d34,
        0xd320_d86d_2a51_9956,
        0xcc4f_dd1a_7d90_8b66,
        0x9cf2_6890_63db_d80c,
        0x8ffc_389c_b473_e63e,
        0xf21f_9de5_8d29_7d1c,
        0xc0dc_2f46_a6cc_e040,
        0xb992_abfe_2b45_f844,
        0x7ffe_7b9b_a320_872e,
        0x525a_0e7f_dae6_c123,
        0xf464_aeb2_6734_9c8c,
        0x45cd_5928_705b_0979,
        0x3a3e_35e3_ca99_13a5,
        0xa91d_c74e_4ade_3b35,
        0xfb0b_ed02_ef6c_d00d,
        0x88d9_3cb4_4ab1_e1f4,
        0x540f_11d6_43c5_e663,
        0x2370_dd1f_8c21_d1bc,
        0x8115_7b6c_16a7_b60d,
        0x4d54_b9e5_7a8f_f9bf,
        0x759f_1278_1f2a_753e,
        0xcea1_a3be_bf18_6b91,
        0x2cf5_08d3_ada2_6206,
        0xb610_1c2d_a3c3_3057,
        0xb3f4_7496_ae3a_36a1,
        0x626b_5754_7b10_8392,
        0xc1d2_3632_99e4_1531,
        0x667c_c192_3f1a_d944,
        0x6570_4ffe_c813_8825,
        0x24f2_80d1_c289_49a6,
        0xc2ca_1ced_faf8_876b,
        0xc216_4bfc_9f04_2196,
        0xa16e_9c93_68b1_d623,
        0x49fb_169c_8b51_14fd,
        0x9f31_43f8_df07_4c46,
        0xc6fd_af24_12cc_86b3,
        0x7eaf_49d1_0a52_098f,
        0x1cf3_1355_9d29_2f9a,
        0xc44a_30dd_a2f4_1f12,
        0x36fa_e989_43a7_1ed0,
        0x318f_b34c_73f0_bce6,
        0xa27a_bf36_70a7_e980,
        0xb4bc_c0db_243c_6d75,
        0x23f8_d852_fdb7_1513,
        0x8f03_5f4d_a67d_8a08,
        0xd89c_d0e5_b7e8_f148,
        0xf6f4_e6bc_f7a6_44ee,
        0xaec5_9ad8_0f18_37f2,
        0xc3b2_f615_4b66_94e0,
        0x9d19_9062_b7bb_b3a8,
    ];

    #[test]
    fn the_published_vectors() {
        let key = SipKey::new(0x0706_0504_0302_0100, 0x0f0e_0d0c_0b0a_0908);
        let input: Vec<u8> = (0_u8..64).collect();
        for (length, expected) in VECTORS.iter().enumerate() {
            assert_eq!(
                siphash13(key, &input[..length]),
                *expected,
                "{length} octets"
            );
        }
    }

    #[test]
    fn the_key_is_kept_out_of_debug_output() {
        let key = SipKey::new(0x1122_3344_5566_7788, 0x99aa_bbcc_ddee_ff00);
        assert_eq!(format!("{key:?}"), "SipKey(..)");
        let hash = super::SipHasher13::new(key);
        assert_eq!(format!("{hash:?}"), "SipHasher13(..)");
        assert_eq!(key.halves(), (0x1122_3344_5566_7788, 0x99aa_bbcc_ddee_ff00));
    }

    proptest! {
        /// Against a second implementation, for any key and any input.
        #[test]
        fn agrees_with_a_reference_implementation(
            k0 in any::<u64>(),
            k1 in any::<u64>(),
            data in proptest::collection::vec(any::<u8>(), 0..300),
        ) {
            let mut reference = SipHasher13::new_with_keys(k0, k1);
            reference.write(&data);
            prop_assert_eq!(siphash13(SipKey::new(k0, k1), &data), reference.finish());
        }

        #[test]
        fn any_split_agrees_with_a_single_write(
            parts in proptest::collection::vec(proptest::collection::vec(any::<u8>(),0..40),0..24)
        ) {
            let key = SipKey::new(7,42);
            let mut hash = super::SipHasher13::new(key);
            for part in &parts {
                hash.update(part);
            }
            prop_assert_eq!(hash.finish(),siphash13(key,&parts.concat()));
        }

        /// The length is part of the hash: a zero more is another input.
        #[test]
        fn trailing_zeros_change_the_hash(k0 in any::<u64>(), zeros in 0_usize..20) {
            let key = SipKey::new(k0, !k0);
            let shorter = std::vec![0_u8; zeros];
            let longer = std::vec![0_u8; zeros.saturating_add(1)];
            prop_assert_ne!(siphash13(key, &shorter), siphash13(key, &longer));
        }
    }

    #[test]
    fn inputs_of_256_octets_and_more() {
        // only the length's low octet is mixed in, as the reference does
        let key = SipKey::new(1, 2);
        for length in [255_usize, 256, 257, 511, 512, 1000] {
            let data = std::vec![0xA5_u8; length];
            let mut reference = SipHasher13::new_with_keys(1, 2);
            reference.write(&data);
            assert_eq!(siphash13(key, &data), reference.finish(), "{length}");
        }
    }
}
