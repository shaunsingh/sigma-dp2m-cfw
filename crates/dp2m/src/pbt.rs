//! lightweight formal methods: deterministic seeded PRNG and shrinking engine (zero external crates)

/// deterministic SplitMix64 PRNG
#[derive(Clone, Copy, Debug)]
pub struct Rng(u64);

#[allow(dead_code)]
impl Rng {
    pub fn new(seed: u64) -> Self {
        let env_seed = std::env::var("DP2M_PBT_SEED")
            .ok()
            .and_then(|s| s.strip_prefix("0x").map_or_else(|| s.parse().ok(), |h| u64::from_str_radix(h, 16).ok()));
        Self(env_seed.unwrap_or(seed))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn next_u8(&mut self) -> u8 {
        (self.next_u64() >> 56) as u8
    }

    pub fn range(&mut self, lo: u32, hi_excl: u32) -> u32 {
        debug_assert!(lo < hi_excl);
        lo + (self.next_u64() as u32 % (hi_excl - lo))
    }

    pub fn usize(&mut self, hi_excl: usize) -> usize {
        debug_assert!(hi_excl > 0);
        (self.next_u64() as usize) % hi_excl
    }

    pub fn bool(&mut self) -> bool {
        (self.next_u64() & 1) != 0
    }
}

/// shrink a sequence by halving chunks, trimming prefixes/suffixes, and dropping single items
pub fn shrink_seq<T: Clone>(xs: &[T]) -> Vec<Vec<T>> {
    let n = xs.len();
    if n <= 1 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mid = n / 2;
    out.push(xs[..mid].to_vec());
    out.push(xs[mid..].to_vec());
    if n > 2 {
        out.push(xs[..n - 1].to_vec());
        out.push(xs[1..].to_vec());
    }
    for i in 0..n {
        let mut v = Vec::with_capacity(n - 1);
        v.extend_from_slice(&xs[..i]);
        v.extend_from_slice(&xs[i + 1..]);
        out.push(v);
    }
    out
}

/// run `trials` seeded property tests; on failure, shrink to a minimal counterexample before panicking
pub fn check_prop<T, G, S, P>(name: &str, seed: u64, trials: usize, mut make: G, mut shrink: S, mut prop: P)
where
    T: std::fmt::Debug,
    G: FnMut(&mut Rng) -> T,
    S: FnMut(&T) -> Vec<T>,
    P: FnMut(&T) -> Result<(), String>,
{
    let mut rng = Rng::new(seed);
    for trial in 0..trials {
        let input = make(&mut rng);
        if let Err(mut err) = prop(&input) {
            let mut best = input;
            let mut steps = 0usize;
            while steps < 128 {
                let mut improved = false;
                for cand in shrink(&best) {
                    if let Err(e) = prop(&cand) {
                        best = cand;
                        err = e;
                        steps += 1;
                        improved = true;
                        break;
                    }
                }
                if !improved {
                    break;
                }
            }
            panic!(
                "PBT '{name}' failed (seed={seed:#x}, trial={trial}/{trials}, shrink_steps={steps}):\n  error: {err}\n  minimal counterexample: {best:?}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrink_seq_minimizes_failing_counterexample() {
        // property fails iff sequence contains both 7 and 13 in order
        let prop = |xs: &Vec<u8>| -> Result<(), String> {
            let mut seen7 = false;
            for &x in xs {
                if x == 7 {
                    seen7 = true;
                } else if x == 13 && seen7 {
                    return Err("forbidden 7 -> 13".into());
                }
            }
            Ok(())
        };
        let mut best = vec![1, 2, 7, 3, 4, 5, 13, 9, 10];
        assert!(prop(&best).is_err());
        loop {
            let mut improved = false;
            for cand in shrink_seq(&best) {
                if prop(&cand).is_err() {
                    best = cand;
                    improved = true;
                    break;
                }
            }
            if !improved {
                break;
            }
        }
        assert_eq!(best, vec![7, 13]);
    }
}
