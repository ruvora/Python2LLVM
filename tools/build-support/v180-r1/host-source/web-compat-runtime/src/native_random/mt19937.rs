//! MT19937 state and output for the CPython 3.14.8 `_random.Random` provider.
//!
//! The seeding and output conventions follow `Modules/_randommodule.c`.
//! The provider converts Python integers and obtains OS entropy separately.

pub(crate) const STATE_WORDS: usize = 624;
const PERIOD_OFFSET: usize = 397;
const HIGH_BIT: u32 = 0x8000_0000;
const LOW_BITS: u32 = 0x7fff_ffff;
const TWIST_MATRIX: u32 = 0x9908_b0df;

#[derive(Debug)]
pub(crate) struct Mt19937 {
    words: [u32; STATE_WORDS],
    index: usize,
}

impl Mt19937 {
    pub(crate) fn unseeded() -> Self {
        Self { words: [0; STATE_WORDS], index: 0 }
    }

    /// Use little-endian 32-bit words of the unsigned seed. An empty slice
    /// represents the same integer as a single zero word.
    pub(crate) fn from_seed_words(seed: &[u32]) -> Self {
        let seed = if seed.is_empty() { &[0] } else { seed };
        let mut words = [0; STATE_WORDS];
        words[0] = 19_650_218_u32;
        for index in 1..STATE_WORDS {
            let previous = words[index - 1];
            words[index] = (previous ^ (previous >> 30))
                .wrapping_mul(1_812_433_253)
                .wrapping_add(index as u32);
        }

        let mut index = 1;
        let mut seed_index = 0;
        for _ in 0..STATE_WORDS.max(seed.len()) {
            let previous = words[index - 1];
            words[index] = (words[index] ^ (previous ^ (previous >> 30)).wrapping_mul(1_664_525))
                .wrapping_add(seed[seed_index])
                .wrapping_add(seed_index as u32);
            index = advance_seed_index(&mut words, index);
            seed_index = (seed_index + 1) % seed.len();
        }

        for _ in 1..STATE_WORDS {
            let previous = words[index - 1];
            words[index] = (words[index] ^ (previous ^ (previous >> 30)).wrapping_mul(1_566_083_941))
                .wrapping_sub(index as u32);
            index = advance_seed_index(&mut words, index);
        }
        words[0] = HIGH_BIT;
        Self {
            words,
            index: STATE_WORDS,
        }
    }

    pub(crate) fn from_state(words: [u32; STATE_WORDS], index: usize) -> Option<Self> {
        (index <= STATE_WORDS).then_some(Self { words, index })
    }

    pub(crate) fn state(&self) -> (&[u32; STATE_WORDS], usize) {
        (&self.words, self.index)
    }

    pub(crate) fn random(&mut self) -> f64 {
        let upper = u64::from(self.next_u32() >> 5);
        let lower = u64::from(self.next_u32() >> 6);
        ((upper << 26) | lower) as f64 * (1.0 / (1_u64 << 53) as f64)
    }

    /// Return the unsigned result as little-endian base-2^32 words.
    /// An empty result for zero bits leaves the generator untouched.
    pub(crate) fn getrandbits_words(&mut self, bits: u64) -> Option<Vec<u32>> {
        let word_bits = u64::from(u32::BITS);
        let word_count = usize::try_from(bits.div_ceil(word_bits)).ok()?;
        let full_words = bits / word_bits;
        let tail_bits = (bits % word_bits) as u32;
        let mut words = Vec::new();
        words.try_reserve_exact(word_count).ok()?;

        for _ in 0..full_words {
            words.push(self.next_u32());
        }
        if tail_bits != 0 {
            words.push(self.next_u32() >> (u32::BITS - tail_bits));
        }
        Some(words)
    }

    fn next_u32(&mut self) -> u32 {
        if self.index == STATE_WORDS {
            for index in 0..STATE_WORDS {
                let next_index = (index + 1) % STATE_WORDS;
                let period_index = (index + PERIOD_OFFSET) % STATE_WORDS;
                let combined = (self.words[index] & HIGH_BIT) | (self.words[next_index] & LOW_BITS);
                let matrix = if combined & 1 == 0 { 0 } else { TWIST_MATRIX };
                self.words[index] = self.words[period_index] ^ (combined >> 1) ^ matrix;
            }
            self.index = 0;
        }

        let mut word = self.words[self.index];
        self.index += 1;
        word ^= word >> 11;
        word ^= (word << 7) & 0x9d2c_5680;
        word ^= (word << 15) & 0xefc6_0000;
        word ^ (word >> 18)
    }
}

fn advance_seed_index(words: &mut [u32; STATE_WORDS], index: usize) -> usize {
    if index + 1 == STATE_WORDS {
        words[0] = words[STATE_WORDS - 1];
        1
    } else {
        index + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reproduces_seeded_python_float_and_bit_streams() {
        let mut rng = Mt19937::from_seed_words(&[42]);
        assert_eq!(rng.random(), 0.6394267984578837);
        assert_eq!(rng.random(), 0.025010755222666936);
        assert_eq!(rng.random(), 0.27502931836911926);

        let mut rng = Mt19937::from_seed_words(&[]);
        assert_eq!(rng.getrandbits_words(0).unwrap(), Vec::<u32>::new());
        assert_eq!(rng.getrandbits_words(65).unwrap(), [0xd82c_07cd, 0x629f_6fbe, 1]);

        let mut rng = Mt19937::from_seed_words(&[42]);
        assert_eq!(rng.getrandbits_words(5).unwrap(), [20]);
        assert_eq!(rng.getrandbits_words(32).unwrap(), [478_163_327]);
    }

    #[test]
    fn restores_state_near_twist_boundary() {
        let mut rng = Mt19937::from_seed_words(&[42]);
        for _ in 0..(STATE_WORDS - 1) {
            rng.next_u32();
        }
        let (words, index) = rng.state();
        assert_eq!(index, STATE_WORDS - 1);
        let mut restored = Mt19937::from_state(*words, index).unwrap();
        assert!(Mt19937::from_state(*words, STATE_WORDS + 1).is_none());
        for _ in 0..4 {
            assert_eq!(rng.next_u32(), restored.next_u32());
        }
    }
}
