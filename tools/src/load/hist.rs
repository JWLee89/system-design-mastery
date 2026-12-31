//! Log-bucketed histogram over u64 values (we record microseconds).
//! Values < 256 are exact; above that each power of two is split into 128 sub-buckets, so a bucket's
//! width is at most 1/128 (0.78%) of its lower bound and reporting the bucket midpoint gives <= 0.4% error.

#[derive(Clone, Default)]
pub struct Hist {
    counts: Vec<u64>,
    n: u64,
    sum: u128,
    min: u64,
    max: u64,
}

fn idx(v: u64) -> usize {
    if v < 256 {
        v as usize
    } else {
        let bits = 64 - v.leading_zeros();
        let shift = bits - 8;
        (256 + (shift as u64 - 1) * 128 + ((v >> shift) - 128)) as usize
    }
}

fn bounds(i: usize) -> (u64, u64) {
    if i < 256 {
        (i as u64, i as u64)
    } else {
        let j = (i - 256) as u64;
        let shift = j / 128 + 1;
        let sub = j % 128 + 128;
        let lo = sub << shift;
        (lo, lo + (1u64 << shift) - 1)
    }
}

impl Hist {
    pub fn new() -> Hist {
        Hist::default()
    }
    pub fn record(&mut self, v: u64) {
        let i = idx(v);
        if i >= self.counts.len() {
            self.counts.resize(i + 1, 0);
        }
        self.counts[i] += 1;
        if self.n == 0 || v < self.min {
            self.min = v;
        }
        if v > self.max {
            self.max = v;
        }
        self.n += 1;
        self.sum += v as u128;
    }
    pub fn merge(&mut self, o: &Hist) {
        if o.n == 0 {
            return;
        }
        if o.counts.len() > self.counts.len() {
            self.counts.resize(o.counts.len(), 0);
        }
        for (a, b) in self.counts.iter_mut().zip(&o.counts) {
            *a += *b;
        }
        if self.n == 0 || o.min < self.min {
            self.min = o.min;
        }
        self.max = self.max.max(o.max);
        self.n += o.n;
        self.sum += o.sum;
    }
    pub fn count(&self) -> u64 {
        self.n
    }
    pub fn min(&self) -> u64 {
        self.min
    }
    pub fn max(&self) -> u64 {
        self.max
    }
    pub fn mean(&self) -> f64 {
        if self.n == 0 { 0.0 } else { self.sum as f64 / self.n as f64 }
    }
    /// q in [0,1]. Returns 0 when empty.
    pub fn quantile(&self, q: f64) -> u64 {
        if self.n == 0 {
            return 0;
        }
        let target = ((q * self.n as f64).ceil() as u64).clamp(1, self.n);
        let mut acc = 0;
        for (i, c) in self.counts.iter().enumerate() {
            acc += c;
            if acc >= target {
                let (lo, hi) = bounds(i);
                return ((lo + hi) / 2).clamp(self.min, self.max);
            }
        }
        self.max
    }
    pub fn clear(&mut self) {
        *self = Hist::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn index_roundtrip() {
        for v in [0u64, 1, 255, 256, 257, 511, 512, 1000, 123_456, 9_999_999, 1 << 40] {
            let (lo, hi) = bounds(idx(v));
            assert!(lo <= v && v <= hi, "{v} not in {lo}..{hi}");
            if v >= 256 {
                assert!((hi - lo + 1) as f64 / lo as f64 <= 1.0 / 128.0 + 1e-9);
            }
        }
    }
    #[test]
    fn quantile_error_within_one_percent() {
        let mut h = Hist::new();
        let mut vals: Vec<u64> = (0..100_000u64).map(|i| 50 + (i * i) % 5_000_000).collect();
        for v in &vals {
            h.record(*v);
        }
        vals.sort();
        for q in [0.5, 0.9, 0.99, 0.999] {
            let exact = vals[((q * vals.len() as f64).ceil() as usize - 1).min(vals.len() - 1)] as f64;
            let got = h.quantile(q) as f64;
            assert!(((got - exact) / exact).abs() <= 0.01, "q={q} exact={exact} got={got}");
        }
        assert_eq!(h.count(), 100_000);
        assert_eq!(h.min(), *vals.first().unwrap());
        assert_eq!(h.max(), *vals.last().unwrap());
    }
    #[test]
    fn merge_equals_single() {
        let (mut a, mut b, mut c) = (Hist::new(), Hist::new(), Hist::new());
        for v in 1..5000u64 {
            c.record(v * 7);
            if v % 2 == 0 { a.record(v * 7) } else { b.record(v * 7) }
        }
        a.merge(&b);
        assert_eq!(a.quantile(0.99), c.quantile(0.99));
        assert_eq!(a.count(), c.count());
    }
}
