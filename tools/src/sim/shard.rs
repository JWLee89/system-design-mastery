//! `sdm sim shard`: key placement schemes, load imbalance and key movement on topology change.
use super::{mix64, Args, Rng};

const HELP: &str = "usage: sdm sim shard --nodes N --keys K [--scheme mod|range|consistent|rendezvous|jump] [--vnodes V]
                     [--dist uniform|zipf:S] [--requests R] [--add-node | --remove-node I] [--seed 42]
  K distinct keys (ids 0..K-1; with zipf, id 0 is the hottest). Load = R requests (default 10*K) drawn from --dist
  and placed by the scheme; prints per-node load, imbalance = max/mean, and stddev (absolute and as % of mean).
  mod: hash%N; range: K split in N equal contiguous id ranges (no hashing); consistent: hash ring, V virtual
  nodes per node (default 100); rendezvous: highest-random-weight; jump: jump consistent hash.
  --add-node adds node N; --remove-node I removes node I (mod/range/jump renumber the survivors, so mod moves
  ~(N-1)/N of keys and jump only supports sensible removal of the last node). Then prints moved_keys = fraction of
  the K keys whose node changed (and the same weighted by request load).";

enum Scheme {
    Mod,
    Range(u64),
    Ring(Vec<(u64, u32)>),
    Rendezvous,
    Jump,
}

struct Placer {
    s: Scheme,
    nodes: Vec<u32>,
}

fn jump(mut key: u64, n: u64) -> u64 {
    let (mut b, mut j) = (-1i64, 0i64);
    while j < n as i64 {
        b = j;
        key = key.wrapping_mul(2862933555777941757).wrapping_add(1);
        j = ((b + 1) as f64 * ((1u64 << 31) as f64 / ((key >> 33) + 1) as f64)) as i64;
    }
    b as u64
}

impl Placer {
    fn new(scheme: &str, nodes: Vec<u32>, vnodes: u64, keys: u64) -> Result<Placer, String> {
        let s = match scheme {
            "mod" => Scheme::Mod,
            "range" => Scheme::Range(keys),
            "rendezvous" => Scheme::Rendezvous,
            "jump" => Scheme::Jump,
            "consistent" => {
                let mut r: Vec<(u64, u32)> = nodes
                    .iter()
                    .flat_map(|&n| (0..vnodes).map(move |v| (mix64(mix64(n as u64 + 1) ^ (v + 1)), n)))
                    .collect();
                r.sort();
                Scheme::Ring(r)
            }
            o => return Err(format!("usage: unknown scheme '{o}'")),
        };
        Ok(Placer { s, nodes })
    }
    fn place(&self, key: u64) -> u32 {
        let h = mix64(key ^ 0xabcdef12345);
        let n = self.nodes.len() as u64;
        match &self.s {
            Scheme::Mod => self.nodes[(h % n) as usize],
            Scheme::Range(k) => self.nodes[((key as u128 * n as u128) / *k as u128).min(n as u128 - 1) as usize],
            Scheme::Jump => self.nodes[jump(h, n) as usize],
            Scheme::Rendezvous => *self.nodes.iter().max_by_key(|&&id| mix64(h ^ mix64(id as u64 + 7))).unwrap(),
            Scheme::Ring(r) => {
                let i = r.partition_point(|&(p, _)| p < h);
                r[if i == r.len() { 0 } else { i }].1
            }
        }
    }
}

struct Zipf {
    cdf: Vec<f64>,
}
impl Zipf {
    fn new(k: u64, s: f64) -> Zipf {
        let mut acc = 0.0;
        let mut cdf: Vec<f64> = (1..=k).map(|i| { acc += (i as f64).powf(-s); acc }).collect();
        for c in cdf.iter_mut() { *c /= acc; }
        Zipf { cdf }
    }
    fn sample(&self, r: &mut Rng) -> u64 {
        let u = r.f64();
        (self.cdf.partition_point(|&c| c < u) as u64).min(self.cdf.len() as u64 - 1)
    }
}

fn stats(load: &[u64]) -> (f64, f64, f64) {
    let n = load.len() as f64;
    let mean = load.iter().sum::<u64>() as f64 / n;
    let sd = (load.iter().map(|&l| (l as f64 - mean).powi(2)).sum::<f64>() / n).sqrt();
    (mean, *load.iter().max().unwrap() as f64 / mean, sd)
}

pub fn run(a: Args) -> Result<(), String> {
    if a.help() {
        println!("{HELP}");
        return Ok(());
    }
    let n = a.count_or("nodes", 0)?;
    let keys = a.count_or("keys", 0)?;
    if n == 0 || keys == 0 {
        return Err("usage: --nodes N and --keys K are required (see --help)".into());
    }
    let scheme = a.str_or("scheme", "consistent");
    let vn = a.count_or("vnodes", 100)?;
    let reqs = a.count_or("requests", keys * 10)?;
    let mut rng = Rng::new(a.seed()?);
    let zipf = match a.str_or("dist", "uniform") {
        "uniform" => None,
        d => Some(Zipf::new(keys, d.strip_prefix("zipf:").and_then(|s| s.parse().ok()).ok_or("usage: --dist uniform|zipf:S")?)),
    };
    let nodes: Vec<u32> = (0..n as u32).collect();
    let before = Placer::new(scheme, nodes.clone(), vn, keys)?;
    // request counts per key (as load weights), then per node
    let mut kl = vec![0u64; keys as usize];
    for _ in 0..reqs {
        let k = match &zipf { Some(z) => z.sample(&mut rng), None => rng.below(keys) };
        kl[k as usize] += 1;
    }
    let mut load = vec![0u64; n as usize];
    let pl: Vec<u32> = (0..keys).map(|k| before.place(k)).collect();
    for (k, &c) in kl.iter().enumerate() { load[pl[k] as usize] += c; }
    let (mean, imb, sd) = stats(&load);
    println!("scheme={scheme} nodes={n} keys={keys} requests={reqs} dist={}", a.str_or("dist", "uniform"));
    println!("load: {:?}", load);
    println!("imbalance_max_over_mean={imb:.4} stddev={sd:.1} stddev_pct_of_mean={:.2}%", 100.0 * sd / mean);
    let after_nodes = if a.flag("add-node") {
        let mut v = nodes.clone();
        v.push(n as u32);
        Some(v)
    } else if let Some(i) = a.get("remove-node") {
        let i: u32 = i.parse().map_err(|_| "usage: --remove-node I")?;
        if i as u64 >= n || n < 2 { return Err("usage: --remove-node out of range".into()); }
        Some(nodes.iter().copied().filter(|&x| x != i).collect())
    } else { None };
    if let Some(an) = after_nodes {
        let after = Placer::new(scheme, an.clone(), vn, keys)?;
        let (mut moved, mut mw) = (0u64, 0u64);
        let mut l2 = vec![0u64; an.len()];
        for k in 0..keys {
            let t = after.place(k);
            l2[an.iter().position(|&x| x == t).unwrap()] += kl[k as usize];
            if t != pl[k as usize] { moved += 1; mw += kl[k as usize]; }
        }
        let (_, imb2, sd2) = stats(&l2);
        println!("after: nodes={} load: {:?}", an.len(), l2);
        println!("after_imbalance_max_over_mean={imb2:.4} stddev={sd2:.1}");
        println!("moved_keys={:.4} moved_load={:.4} (ideal minimal: {:.4})", moved as f64 / keys as f64, mw as f64 / reqs.max(1) as f64,
            1.0 / if a.flag("add-node") { n as f64 + 1.0 } else { n as f64 });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn moved(scheme: &str, add: bool) -> f64 {
        let keys = 20000;
        let n0: Vec<u32> = (0..10).collect();
        let n1: Vec<u32> = if add { (0..11).collect() } else { (1..10).collect() };
        let (a, b) = (Placer::new(scheme, n0, 100, keys).unwrap(), Placer::new(scheme, n1, 100, keys).unwrap());
        (0..keys).filter(|&k| a.place(k) != b.place(k)).count() as f64 / keys as f64
    }
    #[test]
    fn movement() {
        assert!((moved("mod", true) - 10.0 / 11.0).abs() < 0.03);
        for s in ["consistent", "rendezvous", "jump"] {
            let m = moved(s, true);
            assert!((m - 1.0 / 11.0).abs() < 0.04, "{s} {m}");
        }
        assert!(moved("rendezvous", false) < 0.15);
    }
}
