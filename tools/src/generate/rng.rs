//! Deterministic PRNG and samplers, all hand-written (std only).
//!
//! * `Rng` is xoshiro256** seeded through splitmix64. Output depends only on the seed, never on the
//!   platform, so generated files are byte-identical everywhere (the only float-library dependence is
//!   `ln`/`exp`/`sin` in a few samplers: see the note on `Zipf`).
//! * `Rng::keyed(seed, salt, index)` derives an independent stream per row index. Row N of a table is
//!   therefore the same whether you generate `--start-id 1 --count 10m` or only `--start-id 5000001
//!   --count 1m`, so a big dataset can be produced in parallel chunks.
//! * `Zipf` samples ranks 1..=n with P(k) proportional to k^-s using rejection-inversion (Hormann and
//!   Derflinger 1996), O(1) memory and expected O(1) time for any n up to 2^53 and any s >= 0, so
//!   keyspaces of billions are fine (no CDF table). Float note: `exp`/`ln` come from the platform libm; a
//!   libm that differs in the last ulp could in principle flip a rare acceptance decision, so
//!   cross-platform identity is guaranteed for integer-only paths and holds in practice for Zipf.

pub fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    mix64(*state)
}

/// splitmix64 finalizer: a strong 64-bit bit mixer, also used as a stateless hash.
pub fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

pub fn hash_str(s: &str) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for b in s.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01B3);
    }
    mix64(h)
}

#[derive(Clone)]
pub struct Rng {
    s: [u64; 4],
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        let mut sm = seed;
        let s = [splitmix64(&mut sm), splitmix64(&mut sm), splitmix64(&mut sm), splitmix64(&mut sm)];
        Rng { s }
    }

    /// Independent stream for (seed, table salt, row index).
    pub fn keyed(seed: u64, salt: u64, index: u64) -> Rng {
        Rng::new(mix64(seed ^ salt.wrapping_mul(0xD6E8_FEB8_6659_FD93)) ^ index.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let r = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        r
    }

    /// Uniform in [0, 1) with 53 bits.
    #[inline]
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// Uniform in (0, 1], safe for ln().
    #[inline]
    pub fn f64_open(&mut self) -> f64 {
        1.0 - self.f64()
    }

    /// Unbiased uniform in [0, n) (Lemire's multiply-shift with rejection). n must be > 0.
    #[inline]
    pub fn below(&mut self, n: u64) -> u64 {
        debug_assert!(n > 0);
        let mut m = (self.next_u64() as u128) * (n as u128);
        let mut lo = m as u64;
        if lo < n {
            let t = n.wrapping_neg() % n;
            while lo < t {
                m = (self.next_u64() as u128) * (n as u128);
                lo = m as u64;
            }
        }
        (m >> 64) as u64
    }

    /// Uniform in [lo, hi] inclusive.
    #[inline]
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as u64) as i64
    }

    #[inline]
    pub fn chance(&mut self, p: f64) -> bool {
        self.f64() < p
    }

    /// Standard normal via Box-Muller (one value per call; the sibling value is discarded to keep the
    /// stream position independent of caller patterns).
    pub fn normal(&mut self) -> f64 {
        let u1 = self.f64_open();
        let u2 = self.f64();
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }

    pub fn lognormal(&mut self, median: f64, sigma: f64) -> f64 {
        median * (sigma * self.normal()).exp()
    }

    /// Exponential with the given rate (events per unit).
    pub fn exp(&mut self, rate: f64) -> f64 {
        -self.f64_open().ln() / rate
    }

    /// Poisson. Knuth for small lambda, normal approximation above 30.
    pub fn poisson(&mut self, lambda: f64) -> u64 {
        if lambda <= 0.0 {
            return 0;
        }
        if lambda > 30.0 {
            return (lambda + lambda.sqrt() * self.normal()).round().max(0.0) as u64;
        }
        let l = (-lambda).exp();
        let (mut k, mut p) = (0u64, 1.0f64);
        loop {
            p *= self.f64();
            if p <= l {
                return k;
            }
            k += 1;
        }
    }

    /// Pick an index using integer weights (cumulative scan; for small tables).
    pub fn weighted(&mut self, cum: &[u32]) -> usize {
        let total = *cum.last().unwrap() as u64;
        let x = self.below(total) as u32;
        cum.iter().position(|&c| x < c).unwrap()
    }
}

pub fn cumulative(weights: &[u32]) -> Vec<u32> {
    let mut acc = 0;
    weights
        .iter()
        .map(|w| {
            acc += w;
            acc
        })
        .collect()
}

/// Zipf(n, s) over ranks 1..=n by rejection-inversion. Rank 1 is the most popular.
#[derive(Clone, Debug)]
pub struct Zipf {
    n: f64,
    s: f64,
    h_x1: f64,
    h_n: f64,
    thresh: f64,
}

fn helper1(x: f64) -> f64 {
    if x.abs() > 1e-8 { x.ln_1p() / x } else { 1.0 - x * (0.5 - x * (1.0 / 3.0 - x * 0.25)) }
}
fn helper2(x: f64) -> f64 {
    if x.abs() > 1e-8 { x.exp_m1() / x } else { 1.0 + x * 0.5 * (1.0 + x / 3.0 * (1.0 + 0.25 * x)) }
}

impl Zipf {
    pub fn new(n: u64, s: f64) -> Result<Zipf, String> {
        if n == 0 {
            return Err("zipf: keyspace must be > 0".into());
        }
        if !(s >= 0.0) || !s.is_finite() {
            return Err(format!("zipf: exponent must be >= 0, got {s}"));
        }
        let mut z = Zipf { n: n as f64, s, h_x1: 0.0, h_n: 0.0, thresh: 0.0 };
        z.h_x1 = z.h_integral(1.5) - 1.0;
        z.h_n = z.h_integral(z.n + 0.5);
        z.thresh = 2.0 - z.h_integral_inv(z.h_integral(2.5) - z.h(2.0));
        Ok(z)
    }
    fn h(&self, x: f64) -> f64 {
        (-self.s * x.ln()).exp()
    }
    fn h_integral(&self, x: f64) -> f64 {
        let l = x.ln();
        helper2((1.0 - self.s) * l) * l
    }
    fn h_integral_inv(&self, x: f64) -> f64 {
        let t = (x * (1.0 - self.s)).max(-1.0);
        (helper1(t) * x).exp()
    }
    #[inline]
    pub fn sample(&self, rng: &mut Rng) -> u64 {
        loop {
            let u = self.h_n + rng.f64() * (self.h_x1 - self.h_n);
            let x = self.h_integral_inv(u);
            let k = (x + 0.5).clamp(1.0, self.n).floor();
            if k - x <= self.thresh || u >= self.h_integral(k + 0.5) - self.h(k) {
                return k as u64;
            }
        }
    }
}

/// A rank distribution over 1..=n, parsed from CLI specs such as `zipf:1.1`, `uniform`, `latest`,
/// `hotset:0.1:0.9`.
#[derive(Clone, Debug)]
pub enum Dist {
    Uniform(u64),
    Zipf(Zipf),
    /// Zipf(0.99) measured backwards from the newest key (n), as in YCSB "latest".
    Latest(Zipf, u64),
    /// With probability `prob` pick uniformly from the first `hot` keys, else from the remaining ones.
    Hotset { n: u64, hot: u64, prob: f64 },
}

impl Dist {
    pub fn parse(spec: &str, n: u64, allow_extra: bool) -> Result<Dist, String> {
        let n = n.max(1);
        let parts: Vec<&str> = spec.split(':').collect();
        let bad = |m: &str| format!("usage: bad distribution '{spec}': {m}");
        match parts[0] {
            "uniform" => Ok(Dist::Uniform(n)),
            "zipf" => {
                let s: f64 = parts.get(1).ok_or_else(|| bad("want zipf:S"))?.parse().map_err(|_| bad("S not a number"))?;
                Zipf::new(n, s).map(Dist::Zipf).map_err(|e| bad(&e))
            }
            "latest" if allow_extra => Ok(Dist::Latest(Zipf::new(n, 0.99).unwrap(), n)),
            "hotset" if allow_extra => {
                let f: f64 = parts.get(1).ok_or_else(|| bad("want hotset:FRAC:PROB"))?.parse().map_err(|_| bad("FRAC"))?;
                let p: f64 = parts.get(2).ok_or_else(|| bad("want hotset:FRAC:PROB"))?.parse().map_err(|_| bad("PROB"))?;
                if !(0.0..=1.0).contains(&f) || !(0.0..=1.0).contains(&p) {
                    return Err(bad("FRAC and PROB must be in [0,1]"));
                }
                let hot = ((n as f64 * f).round() as u64).clamp(1, n);
                Ok(Dist::Hotset { n, hot, prob: p })
            }
            _ => Err(bad(if allow_extra { "want uniform | zipf:S | latest | hotset:FRAC:PROB" } else { "want uniform | zipf:S" })),
        }
    }

    /// Returns a rank in 1..=n (1 = hottest for zipf/hotset, newest for latest).
    #[inline]
    pub fn sample(&self, rng: &mut Rng) -> u64 {
        match self {
            Dist::Uniform(n) => 1 + rng.below(*n),
            Dist::Zipf(z) => z.sample(rng),
            Dist::Latest(z, n) => n + 1 - z.sample(rng),
            Dist::Hotset { n, hot, prob } => {
                if *hot == *n || rng.chance(*prob) {
                    1 + rng.below(*hot)
                } else {
                    hot + 1 + rng.below(n - hot)
                }
            }
        }
    }
}

/// Keyed bijection on [0, n) (4-round Feistel + cycle walking). Used to scatter hot ranks across the
/// id space so "hot keys are the lowest ids" does not leak into range-sharding experiments.
pub struct Scramble {
    n: u64,
    half_bits: u32,
    keys: [u64; 4],
}

impl Scramble {
    pub fn new(n: u64, seed: u64) -> Scramble {
        let mut bits: u32 = 2;
        while bits < 64 && (1u128 << bits) < n as u128 {
            bits += 1;
        }
        let half_bits = bits.div_ceil(2);
        let mut sm = seed ^ 0x5CA1_AB1E;
        Scramble { n, half_bits, keys: [splitmix64(&mut sm), splitmix64(&mut sm), splitmix64(&mut sm), splitmix64(&mut sm)] }
    }
    pub fn permute(&self, x: u64) -> u64 {
        let mask = (1u64 << self.half_bits) - 1;
        let mut v = x;
        loop {
            let (mut l, mut r) = (v >> self.half_bits, v & mask);
            for k in self.keys {
                let f = mix64(r ^ k) & mask;
                (l, r) = (r, l ^ f);
            }
            v = (l << self.half_bits) | r;
            if v < self.n {
                return v;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic() {
        let mut a = Rng::new(7);
        let mut b = Rng::new(7);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        assert_ne!(Rng::new(7).next_u64(), Rng::new(8).next_u64());
        assert_eq!(Rng::keyed(1, 2, 3).next_u64(), Rng::keyed(1, 2, 3).next_u64());
        assert_ne!(Rng::keyed(1, 2, 3).next_u64(), Rng::keyed(1, 2, 4).next_u64());
    }

    #[test]
    fn below_is_in_range_and_roughly_uniform() {
        let mut r = Rng::new(1);
        let mut c = [0u32; 10];
        for _ in 0..100_000 {
            c[r.below(10) as usize] += 1;
        }
        for x in c {
            assert!((9_000..11_000).contains(&x), "{c:?}");
        }
    }

    #[test]
    fn zipf_skew_sanity() {
        for &s in &[0.8f64, 1.0, 1.1, 1.5] {
            let n = 1000u64;
            let z = Zipf::new(n, s).unwrap();
            let mut r = Rng::new(42);
            let trials = 1_000_000usize;
            let mut c = vec![0u32; n as usize + 1];
            for _ in 0..trials {
                let k = z.sample(&mut r);
                assert!((1..=n).contains(&k));
                c[k as usize] += 1;
            }
            let norm: f64 = (1..=n).map(|k| (k as f64).powf(-s)).sum();
            for k in [1usize, 2, 5, 10, 100] {
                let expect = (k as f64).powf(-s) / norm;
                let got = c[k] as f64 / trials as f64;
                assert!((got - expect).abs() / expect < 0.08, "s={s} k={k} got={got} expect={expect}");
            }
        }
    }

    #[test]
    fn zipf_huge_keyspace_is_cheap() {
        let z = Zipf::new(10_000_000_000, 1.2).unwrap();
        let mut r = Rng::new(3);
        let mut top = 0;
        for _ in 0..100_000 {
            let k = z.sample(&mut r);
            assert!((1..=10_000_000_000).contains(&k));
            if k <= 10 {
                top += 1;
            }
        }
        assert!(top > 30_000, "top10 mass {top}");
    }

    #[test]
    fn scramble_is_bijection() {
        for n in [1u64, 2, 7, 100, 1000, 4097] {
            let s = Scramble::new(n, 9);
            let mut seen = vec![false; n as usize];
            for x in 0..n {
                let y = s.permute(x);
                assert!(y < n && !seen[y as usize]);
                seen[y as usize] = true;
            }
        }
    }

    #[test]
    fn hotset_mass() {
        let d = Dist::parse("hotset:0.1:0.9", 1000, true).unwrap();
        let mut r = Rng::new(5);
        let hot = (0..100_000).filter(|_| d.sample(&mut r) <= 100).count();
        assert!((88_000..92_000).contains(&hot), "{hot}");
    }
}
