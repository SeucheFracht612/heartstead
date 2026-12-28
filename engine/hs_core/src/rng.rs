//! Repeatable randomness.
//!
//! World generation depends on every bit of this output. Changing any of it changes every world,
//! so the tests pin it to values computed separately.

/// SplitMix64's step between states.
pub(crate) const GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;

/// SplitMix64's output function: every input bit affects every output bit.
pub(crate) fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Where randomness starts, usually from the world seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Seed(pub u64);

impl Seed {
    /// An unrelated seed for one purpose, so that trees and ores do not follow the same pattern.
    pub fn derive(self, purpose: &str) -> Self {
        let mut hasher = blake3::Hasher::new_derive_key("heartstead seed v1");
        hasher.update(&self.0.to_le_bytes());
        hasher.update(purpose.as_bytes());
        let mut bytes = [0; 8];
        hasher.finalize_xof().fill(&mut bytes);
        Self(u64::from_le_bytes(bytes))
    }

    /// Randomness that belongs to one position, whatever was generated before it.
    pub fn at(self, x: i64, y: i64, z: i64) -> Rng {
        let mut state = self.0;
        for coordinate in [x, y, z] {
            state = mix(state.wrapping_add(GAMMA) ^ coordinate.cast_unsigned());
        }
        Rng { state }
    }
}

/// A stream of random numbers (SplitMix64). Not suitable for secrets.
#[derive(Debug, Clone)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: Seed) -> Self {
        Self { state: seed.0 }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(GAMMA);
        mix(self.state)
    }

    /// A number from 0 up to but not including `end`, each equally likely.
    ///
    /// # Panics
    /// If `end` is 0, because there is no such number.
    pub fn below(&mut self, end: u32) -> u32 {
        assert!(end > 0, "below(0) has no possible result");
        // Lemire's method: scale a 32-bit value onto the range, and draw again in the few cases
        // that would make some results more likely than others.
        let surplus = end.wrapping_neg() % end;
        loop {
            let scaled = (self.next_u64() >> 32) * u64::from(end);
            if scaled as u32 >= surplus {
                return (scaled >> 32) as u32;
            }
        }
    }

    /// A number from 0 up to but not including 1.
    pub fn unit_f32(&mut self) -> f32 {
        // An f32 holds 24 bits exactly, so this never rounds up to 1.
        (self.next_u64() >> 40) as f32 / (1u32 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_published_splitmix64_output() {
        let mut rng = Rng::new(Seed(1234567));
        let got: Vec<u64> = (0..5).map(|_| rng.next_u64()).collect();
        let published = [
            6457827717110365317,
            3203168211198807973,
            9817491932198370423,
            4593380528125082431,
            16408922859458223821,
        ];
        assert_eq!(got, published);
    }

    #[test]
    fn position_randomness_matches_reference_values() {
        // From an independent implementation in Python.
        for ((seed, x, y, z), expected) in [
            ((42, 0, 0, 0), [0xc16129ecd0dc5b93, 0x723ad4cbd7c9b07b]),
            ((42, 1, -2, 3), [0x380820d3be5da772, 0x673f0a8754292176]),
            (
                (42, -(1 << 29), (1 << 29) - 1, -1),
                [0x6f136780e1326822, 0xb9207a82259d68bf],
            ),
            ((0, 0, 0, 0), [0x2130748aaac80268, 0x0cc78fb979ce5090]),
        ] {
            let mut rng = Seed(seed).at(x, y, z);
            assert_eq!([rng.next_u64(), rng.next_u64()], expected, "{x} {y} {z}");
        }
    }

    #[test]
    fn derived_seeds_are_stable_and_differ_by_purpose() {
        let trees = Seed(42).derive("trees");
        assert_eq!(trees, Seed(42).derive("trees"));
        assert_ne!(trees, Seed(42).derive("ores"));
        assert_ne!(trees, Seed(43).derive("trees"));
        // From an independent implementation in Python.
        assert_eq!(
            trees,
            Seed(0x7ef89fbd11be2558),
            "changing this changes every world"
        );
    }

    #[test]
    fn neighbouring_positions_are_unrelated() {
        // Half of all bits should differ between neighbours. A weak mix leaves visible patterns.
        let first = |x, y, z| Seed(7).at(x, y, z).next_u64();
        let mut differing = 0;
        let mut pairs = 0;
        for x in -8..8 {
            for y in -8..8 {
                for z in -8..8 {
                    let here = first(x, y, z);
                    for there in [first(x + 1, y, z), first(x, y + 1, z), first(x, y, z + 1)] {
                        differing += (here ^ there).count_ones();
                        pairs += 1;
                    }
                }
            }
        }
        let average = f64::from(differing) / f64::from(pairs);
        assert!((31.5..32.5).contains(&average), "{average} of 64 bits");
    }

    #[test]
    fn below_is_even_where_simple_scaling_is_not() {
        // Scaling 2^32 values onto 3 * 2^30 makes every third result twice as likely.
        let mut rng = Rng::new(Seed(1));
        let mut multiples_of_three = 0;
        for _ in 0..30_000 {
            let n = rng.below(3 << 30);
            assert!(n < 3 << 30);
            multiples_of_three += u32::from(n.is_multiple_of(3));
        }
        assert!(
            (9_700..10_300).contains(&multiples_of_three),
            "{multiples_of_three}"
        );
    }

    #[test]
    fn below_reaches_every_value() {
        let mut rng = Rng::new(Seed(1));
        let mut counts = [0; 6];
        for _ in 0..6_000 {
            counts[rng.below(6) as usize] += 1;
        }
        assert!(counts.iter().all(|n| (850..1150).contains(n)), "{counts:?}");
        assert_eq!(rng.below(1), 0);
    }

    #[test]
    #[should_panic(expected = "below(0)")]
    fn below_zero_is_refused() {
        Rng::new(Seed(1)).below(0);
    }

    #[test]
    fn unit_values_fill_the_range_without_reaching_one() {
        let mut rng = Rng::new(Seed(1));
        let values: Vec<f32> = (0..100_000).map(|_| rng.unit_f32()).collect();
        assert!(values.iter().all(|v| (0.0..1.0).contains(v)));
        let mean = values.iter().map(|v| f64::from(*v)).sum::<f64>() / 100_000.0;
        assert!((0.49..0.51).contains(&mean), "{mean}");
        assert!(values.iter().any(|v| *v < 0.001) && values.iter().any(|v| *v > 0.999));
    }
}
