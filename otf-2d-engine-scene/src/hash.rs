//! FxHash: the fast, non-cryptographic hash rustc uses for its own tables.
//!
//! Written here rather than taken as a dependency (D-83). It identifies
//! content for caching (Doc 03 §3) and makes no claim against adversarial
//! input. Words are mixed as rustc's original `FxHasher` does: rotate, xor,
//! multiply by a constant derived from π.

use core::hash::Hasher;

/// Odd, with bits spread across the word, so the multiply carries every
/// input bit into the high half.
const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

/// A streaming FxHash over bytes.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FxHasher {
    hash: u64,
}

impl FxHasher {
    #[inline]
    fn add_word(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (words, tail) = bytes.as_chunks::<8>();
        for word in words {
            self.add_word(u64::from_le_bytes(*word));
        }
        if !tail.is_empty() {
            let mut word = [0u8; 8];
            word[..tail.len()].copy_from_slice(tail);
            // The length keeps a short tail from colliding with the same
            // bytes followed by zeros.
            self.add_word(u64::from_le_bytes(word) ^ ((tail.len() as u64) << 56));
        }
    }

    #[inline]
    fn write_u8(&mut self, value: u8) {
        self.add_word(u64::from(value));
    }

    #[inline]
    fn write_u32(&mut self, value: u32) {
        self.add_word(u64::from(value));
    }

    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.add_word(value);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(bytes: &[u8]) -> u64 {
        let mut hasher = FxHasher::default();
        hasher.write(bytes);
        hasher.finish()
    }

    #[test]
    fn one_word_matches_the_formula() {
        let word = 0x0102_0304_0506_0708u64;
        assert_eq!(hash(&word.to_le_bytes()), word.wrapping_mul(SEED));
    }

    #[test]
    fn is_deterministic_and_order_sensitive() {
        assert_eq!(hash(b"scene arena"), hash(b"scene arena"));
        assert_ne!(hash(b"ab"), hash(b"ba"));
        assert_ne!(
            hash(&[1, 0, 0, 0, 0, 0, 0, 0, 2]),
            hash(&[2, 0, 0, 0, 0, 0, 0, 0, 1])
        );
    }

    #[test]
    fn a_short_tail_does_not_collide_with_trailing_zeros() {
        assert_ne!(hash(&[7]), hash(&[7, 0]));
        assert_ne!(hash(&[]), hash(&[0]));
        assert_ne!(hash(&[1; 8]), hash(&[1; 9]));
    }

    #[test]
    fn every_input_bit_reaches_the_output() {
        let base = hash(&[0u8; 16]);
        for byte in 0..16 {
            for bit in 0..8 {
                let mut input = [0u8; 16];
                input[byte] = 1 << bit;
                assert_ne!(hash(&input), base, "byte {byte} bit {bit} is ignored");
            }
        }
    }
}
