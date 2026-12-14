//! A fast hasher for the caller-chosen `u64` keys of glyphs and images.
//!
//! Keys are looked up for every glyph of every frame, so SipHash would be a
//! measurable cost. Keys may be anything from sequential ids to full hashes,
//! so they are mixed with the MurmurHash3 finaliser rather than used as-is
//! (hashbrown needs well-distributed high bits too).

use std::hash::{BuildHasherDefault, Hasher};

/// Hasher for `u64` keys. Other inputs work but are hashed slowly.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct KeyHasher(u64);

/// `BuildHasher` for maps keyed by `u64`.
pub(crate) type BuildKeyHasher = BuildHasherDefault<KeyHasher>;

/// MurmurHash3's 64-bit finaliser: every input bit affects every output bit.
const fn fmix64(mut k: u64) -> u64 {
    k ^= k >> 33;
    k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
    k ^= k >> 33;
    k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    k ^= k >> 33;
    k
}

impl Hasher for KeyHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = fmix64(self.0 ^ u64::from(b));
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = fmix64(self.0 ^ n);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::hash::BuildHasher;

    use super::*;

    #[test]
    fn sequential_keys_spread_over_high_bits() {
        let build = BuildKeyHasher::default();
        let mut top_bytes = [false; 256];
        for k in 0..4096u64 {
            top_bytes[(build.hash_one(k) >> 56) as usize] = true;
        }
        assert!(top_bytes.iter().filter(|&&seen| seen).count() > 240);
    }

    #[test]
    fn works_as_a_map_hasher() {
        let mut map: HashMap<u64, u32, BuildKeyHasher> = HashMap::default();
        for k in 0..1000 {
            map.insert(k * 7, k as u32);
        }
        assert_eq!(map.get(&(42 * 7)), Some(&42));
        assert_eq!(map.get(&1), None);
    }
}
