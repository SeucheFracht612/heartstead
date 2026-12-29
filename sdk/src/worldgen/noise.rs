//! Randomness that changes slowly from place to place.

use hs_core::rng::Seed;

/// Smooth noise from about -1 to 1. It is as exact at the edge of the world as in the middle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Noise {
    seed: Seed,
    period: i64,
}

impl Noise {
    /// Hills are about `period` metres apart. It has to be at least 2, because there is nothing
    /// between two neighbours.
    #[track_caller]
    pub fn new(seed: Seed, period: u32) -> Self {
        assert!(period >= 2, "a period of {period} m is too short for noise");
        let period = period.into();
        Self { seed, period }
    }

    pub fn at(&self, x: i64, z: i64) -> f32 {
        // Directions with a length of one. At most, they add up to about 0.7.
        const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
        const DIRECTIONS: [[f32; 2]; 8] = [
            [1.0, 0.0],
            [D, D],
            [0.0, 1.0],
            [-D, D],
            [-1.0, 0.0],
            [-D, -D],
            [0.0, -1.0],
            [D, -D],
        ];
        let [(i, x), (k, z)] = [x, z].map(|n| self.split(n));
        let corner = |a: i64, b: i64| {
            let random = self.seed.at(i + a, 0, k + b).next_u64();
            let [dx, dz] = DIRECTIONS[(random % 8) as usize];
            dx * (x - a as f32) + dz * (z - b as f32)
        };
        let (u, w) = (fade(x), fade(z));
        let near = mix(corner(0, 0), corner(1, 0), u);
        let far = mix(corner(0, 1), corner(1, 1), u);
        mix(near, far, w) * std::f32::consts::SQRT_2
    }

    pub fn at_3d(&self, x: i64, y: i64, z: i64) -> f32 {
        let [(i, x), (j, y), (k, z)] = [x, y, z].map(|n| self.split(n));
        let corner = |a: i64, b: i64, c: i64| {
            let random = self.seed.at(i + a, j + b, k + c).next_u64();
            let (x, y, z) = (x - a as f32, y - b as f32, z - c as f32);
            // The twelve directions towards the edges of a cube.
            let sign = |bit: u64, n: f32| if random & bit == 0 { n } else { -n };
            let (first, second) = match (random >> 2) % 3 {
                0 => (x, y),
                1 => (x, z),
                _ => (y, z),
            };
            sign(1, first) + sign(2, second)
        };
        let (u, v, w) = (fade(x), fade(y), fade(z));
        let row = |b: i64, c: i64| mix(corner(0, b, c), corner(1, b, c), u);
        let near = mix(row(0, 0), row(1, 0), v);
        let far = mix(row(0, 1), row(1, 1), v);
        mix(near, far, w)
    }

    /// In which part of its grid a place lies, and where in there, from 0 to 1.
    fn split(&self, n: i64) -> (i64, f32) {
        let part = n.div_euclid(self.period);
        let inside = n.rem_euclid(self.period) as f32 / self.period as f32;
        (part, inside)
    }
}

/// From 0 to 1, without a visible edge at either end.
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// `a` at 0, `b` at 1, and a straight line in between.
pub(super) fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use hs_core::pos::WORLD_LIMIT;

    use super::*;

    type Line = Box<dyn Fn(i64) -> f32>;

    /// Goes through the noise in every direction, in the middle of the world and at its edges.
    fn lines(seed: u64, period: u32) -> Vec<Line> {
        let noise = Noise::new(Seed(seed), period);
        let mut lines: Vec<Line> = vec![];
        for at in [0, -1000, WORLD_LIMIT - 5000, -WORLD_LIMIT] {
            lines.push(Box::new(move |n| noise.at(at + n, 77)));
            lines.push(Box::new(move |n| noise.at(77, at + n)));
            lines.push(Box::new(move |n| noise.at_3d(at + n, 77, -5)));
            lines.push(Box::new(move |n| noise.at_3d(77, at + n, -5)));
            lines.push(Box::new(move |n| noise.at_3d(77, -5, at + n)));
        }
        lines
    }

    #[test]
    fn it_is_smooth_and_goes_from_about_minus_one_to_one() {
        for period in [2, 3, 10, 50, 333] {
            let (mut low, mut high) = (0.0_f32, 0.0_f32);
            for line in lines(5, period) {
                let values: Vec<_> = (0..5000).map(line).collect();
                let steepest = values.windows(2).map(|pair| (pair[1] - pair[0]).abs());
                let steepest = steepest.fold(0.0, f32::max);
                assert!(steepest <= 5.0 / period as f32, "{period}: {steepest}");
                low = values.iter().copied().fold(low, f32::min);
                high = values.iter().copied().fold(high, f32::max);
                let average = values.iter().sum::<f32>() / 5000.0;
                assert!(average.abs() < 0.2, "{period}: {average}");
            }
            assert!((-1.05..-0.3).contains(&low), "{period}: {low}");
            assert!((0.3..1.05).contains(&high), "{period}: {high}");
        }
    }

    /// Hills stand at other places for every seed, and nowhere twice.
    #[test]
    fn it_never_repeats() {
        let mut seen = vec![];
        for seed in 0..3 {
            for line in lines(seed, 50) {
                seen.push((0..200).map(|n| line(n).to_bits()).collect::<Vec<_>>());
            }
        }
        let count = seen.len();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), count);
    }

    /// At the edge of the world, neighbours are still different. Here and there, the noise is flat
    /// for one period, because all directions around are the same.
    #[test]
    fn it_is_exact_everywhere() {
        for line in lines(1, 200) {
            let same = (0..5000).filter(|n| line(*n) == line(n + 1)).count();
            assert!(same < 1000, "{same}");
        }
    }
}
