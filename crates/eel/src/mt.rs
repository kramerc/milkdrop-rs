//! MT19937 (32-bit Mersenne Twister), used by EEL's `rand()`.
//!
//! The original lazily seeds with the reference default seed 5489 on first use, and its state is
//! process-global. Here it lives in [`crate::Globals`].

const N: usize = 624;
const M: usize = 397;
const MATRIX_A: u32 = 0x9908_b0df;
const UPPER_MASK: u32 = 0x8000_0000;
const LOWER_MASK: u32 = 0x7fff_ffff;

#[derive(Clone)]
pub struct Mt19937 {
    state: Box<[u32; N]>,
    index: usize,
}

impl Default for Mt19937 {
    fn default() -> Self {
        Self::new(5489)
    }
}

impl Mt19937 {
    pub fn new(seed: u32) -> Self {
        let mut state = Box::new([0u32; N]);
        state[0] = seed;
        for i in 1..N {
            let prev = state[i - 1];
            state[i] = 1_812_433_253u32
                .wrapping_mul(prev ^ (prev >> 30))
                .wrapping_add(i as u32);
        }
        Self { state, index: N }
    }

    fn twist(&mut self) {
        let mt = &mut self.state;
        for k in 0..N {
            let y = (mt[k] & UPPER_MASK) | (mt[(k + 1) % N] & LOWER_MASK);
            let mag = if y & 1 != 0 { MATRIX_A } else { 0 };
            mt[k] = mt[(k + M) % N] ^ (y >> 1) ^ mag;
        }
        self.index = 0;
    }

    pub fn next_u32(&mut self) -> u32 {
        if self.index >= N {
            self.twist();
        }
        let mut y = self.state[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^= y >> 18;
        y
    }

    /// EEL `rand(x)`: a float in `[0, max(floor(x), 1)]`, scaled by `1/0xFFFFFFFF`.
    pub fn eel_rand(&mut self, x: f64) -> f64 {
        let mut x = x.floor();
        if x < 1.0 {
            x = 1.0;
        }
        self.next_u32() as f64 * (1.0 / u32::MAX as f64) * x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_sequence() {
        // First outputs of MT19937 with the reference seed 5489.
        let mut mt = Mt19937::default();
        let want = [3_499_211_612u32, 581_869_302, 3_890_346_734, 3_586_334_585];
        for w in want {
            assert_eq!(mt.next_u32(), w);
        }
    }

    #[test]
    fn rand_range() {
        let mut mt = Mt19937::default();
        for _ in 0..1000 {
            let v = mt.eel_rand(10.7);
            assert!((0.0..=10.0).contains(&v));
            let w = mt.eel_rand(-5.0);
            assert!((0.0..=1.0).contains(&w));
        }
    }
}
