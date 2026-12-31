//! `sdm sim cache`: replacement-policy hit ratios on a `sdm gen keys` trace.
use super::{Args, Rng};
use std::collections::{BTreeMap, HashMap, BTreeSet, VecDeque};
use std::io::BufRead;

const HELP: &str = "usage: sdm sim cache --policy lru|lfu|fifo|clock|random|2q|arc --capacity N --trace FILE [--sweep \"100,1000,10000\"]
                     [--seed 42] [--zipf-demo]
  FILE is a `sdm gen keys` CSV (ts_offset_ms,op,key; '-' = stdin). Every row touches the cache; hit ratio is
  computed over GET rows (other ops, e.g. SET, insert/refresh the key but are not counted). A miss inserts the key.
  --sweep prints one line per capacity (a hit-ratio curve); --policy all runs every policy.
  2q = simplified 2Q (A1in 25%, ghost A1out 50%, Am LRU); lfu evicts least-frequent, ties by LRU.";

/// LRU ordered set (also usable as FIFO by not touching).
#[derive(Default)]
struct Lru {
    pos: HashMap<u32, u64>,
    ord: BTreeMap<u64, u32>,
    t: u64,
}
impl Lru {
    fn has(&self, k: u32) -> bool { self.pos.contains_key(&k) }
    fn len(&self) -> usize { self.pos.len() }
    fn push(&mut self, k: u32) {
        if let Some(o) = self.pos.remove(&k) { self.ord.remove(&o); }
        self.t += 1;
        self.pos.insert(k, self.t);
        self.ord.insert(self.t, k);
    }
    fn remove(&mut self, k: u32) -> bool {
        match self.pos.remove(&k) { Some(o) => { self.ord.remove(&o); true } None => false }
    }
    fn pop(&mut self) -> Option<u32> {
        let (&o, &k) = self.ord.iter().next()?;
        self.ord.remove(&o);
        self.pos.remove(&k);
        Some(k)
    }
}

trait Policy {
    /// Returns true on hit; on miss inserts (evicting as needed).
    fn access(&mut self, k: u32) -> bool;
}

struct LruP(usize, Lru);
impl Policy for LruP {
    fn access(&mut self, k: u32) -> bool {
        let hit = self.1.has(k);
        if !hit && self.1.len() >= self.0 { self.1.pop(); }
        self.1.push(k);
        hit
    }
}

struct FifoP(usize, Lru);
impl Policy for FifoP {
    fn access(&mut self, k: u32) -> bool {
        if self.1.has(k) { return true; }
        if self.1.len() >= self.0 { self.1.pop(); }
        self.1.push(k);
        false
    }
}

struct LfuP { cap: usize, m: HashMap<u32, (u64, u64)>, set: BTreeSet<(u64, u64, u32)>, t: u64 }
impl Policy for LfuP {
    fn access(&mut self, k: u32) -> bool {
        self.t += 1;
        if let Some(&(f, t)) = self.m.get(&k) {
            self.set.remove(&(f, t, k));
            self.set.insert((f + 1, self.t, k));
            self.m.insert(k, (f + 1, self.t));
            return true;
        }
        if self.m.len() >= self.cap {
            let e = *self.set.iter().next().unwrap();
            self.set.remove(&e);
            self.m.remove(&e.2);
        }
        self.set.insert((1, self.t, k));
        self.m.insert(k, (1, self.t));
        false
    }
}

struct ClockP { ring: Vec<(u32, bool)>, idx: HashMap<u32, usize>, hand: usize, cap: usize }
impl Policy for ClockP {
    fn access(&mut self, k: u32) -> bool {
        if let Some(&i) = self.idx.get(&k) { self.ring[i].1 = true; return true; }
        if self.ring.len() < self.cap {
            self.idx.insert(k, self.ring.len());
            self.ring.push((k, false));
            return false;
        }
        while self.ring[self.hand].1 {
            self.ring[self.hand].1 = false;
            self.hand = (self.hand + 1) % self.cap;
        }
        self.idx.remove(&self.ring[self.hand].0);
        self.ring[self.hand] = (k, false);
        self.idx.insert(k, self.hand);
        self.hand = (self.hand + 1) % self.cap;
        false
    }
}

struct RandP { cap: usize, v: Vec<u32>, idx: HashMap<u32, usize>, rng: Rng }
impl Policy for RandP {
    fn access(&mut self, k: u32) -> bool {
        if self.idx.contains_key(&k) { return true; }
        if self.v.len() >= self.cap {
            let i = self.rng.below(self.v.len() as u64) as usize;
            let old = self.v.swap_remove(i);
            self.idx.remove(&old);
            if i < self.v.len() { self.idx.insert(self.v[i], i); }
        }
        self.idx.insert(k, self.v.len());
        self.v.push(k);
        false
    }
}

struct TwoQ { cap: usize, kin: usize, kout: usize, a1in: Lru, a1out: Lru, am: Lru }
impl TwoQ {
    fn room(&mut self) {
        if self.a1in.len() + self.am.len() < self.cap { return; }
        if self.a1in.len() > self.kin || self.am.len() == 0 {
            if let Some(x) = self.a1in.pop() {
                self.a1out.push(x);
                if self.a1out.len() > self.kout { self.a1out.pop(); }
            }
        } else { self.am.pop(); }
    }
}
impl Policy for TwoQ {
    fn access(&mut self, k: u32) -> bool {
        if self.am.has(k) { self.am.push(k); return true; }
        if self.a1in.has(k) { return true; }
        self.room();
        if self.a1out.remove(k) { self.am.push(k); } else { self.a1in.push(k); }
        false
    }
}

struct Arc_ { c: usize, p: usize, t1: Lru, t2: Lru, b1: Lru, b2: Lru }
impl Arc_ {
    fn replace(&mut self, in_b2: bool) {
        if self.t1.len() > 0 && (self.t1.len() > self.p || (in_b2 && self.t1.len() == self.p)) {
            let x = self.t1.pop().unwrap();
            self.b1.push(x);
        } else if let Some(x) = self.t2.pop() { self.b2.push(x); }
        else if let Some(x) = self.t1.pop() { self.b1.push(x); }
    }
}
impl Policy for Arc_ {
    fn access(&mut self, k: u32) -> bool {
        if self.t1.remove(k) || self.t2.remove(k) { self.t2.push(k); return true; }
        if self.b1.has(k) {
            self.p = (self.p + (self.b2.len() / self.b1.len()).max(1)).min(self.c);
            self.replace(false);
            self.b1.remove(k);
            self.t2.push(k);
        } else if self.b2.has(k) {
            self.p = self.p.saturating_sub((self.b1.len() / self.b2.len()).max(1));
            self.replace(true);
            self.b2.remove(k);
            self.t2.push(k);
        } else {
            let l1 = self.t1.len() + self.b1.len();
            let total = l1 + self.t2.len() + self.b2.len();
            if l1 >= self.c {
                if self.t1.len() < self.c { self.b1.pop(); self.replace(false); } else { self.t1.pop(); }
            } else if total >= self.c {
                if total >= 2 * self.c { self.b2.pop(); }
                self.replace(false);
            }
            self.t1.push(k);
        }
        false
    }
}

const POLICIES: [&str; 7] = ["lru", "lfu", "fifo", "clock", "random", "2q", "arc"];

fn make(name: &str, c: usize, seed: u64) -> Result<Box<dyn Policy>, String> {
    Ok(match name {
        "lru" => Box::new(LruP(c, Lru::default())),
        "fifo" => Box::new(FifoP(c, Lru::default())),
        "lfu" => Box::new(LfuP { cap: c, m: HashMap::new(), set: BTreeSet::new(), t: 0 }),
        "clock" => Box::new(ClockP { ring: vec![], idx: HashMap::new(), hand: 0, cap: c }),
        "random" => Box::new(RandP { cap: c, v: vec![], idx: HashMap::new(), rng: Rng::new(seed) }),
        "2q" => {
            let kin = (c / 4).max(1);
            Box::new(TwoQ { cap: c, kin, kout: (c / 2).max(1), a1in: Lru::default(), a1out: Lru::default(), am: Lru::default() })
        }
        "arc" => Box::new(Arc_ { c, p: 0, t1: Lru::default(), t2: Lru::default(), b1: Lru::default(), b2: Lru::default() }),
        o => return Err(format!("usage: unknown policy '{o}'")),
    })
}

/// (is_get, key id) list.
fn load(path: &str) -> Result<Vec<(bool, u32)>, String> {
    let rd: Box<dyn BufRead> = if path == "-" {
        Box::new(std::io::BufReader::new(std::io::stdin()))
    } else {
        Box::new(std::io::BufReader::new(std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?))
    };
    let mut ids: HashMap<String, u32> = HashMap::new();
    let mut out = Vec::new();
    for (i, line) in rd.lines().enumerate() {
        let line = line.map_err(|e| e.to_string())?;
        let mut f = line.split(',');
        let (_, op, key) = (f.next(), f.next(), f.next());
        let (Some(op), Some(key)) = (op, key) else { continue };
        if i == 0 && op == "op" { continue; }
        let n = ids.len() as u32;
        let id = *ids.entry(key.to_string()).or_insert(n);
        out.push((op.eq_ignore_ascii_case("GET") || op.eq_ignore_ascii_case("READ"), id));
    }
    Ok(out)
}

fn simulate(name: &str, cap: usize, tr: &[(bool, u32)], seed: u64) -> Result<(u64, u64), String> {
    let mut p = make(name, cap, seed)?;
    let (mut h, mut g) = (0, 0);
    for &(get, k) in tr {
        let hit = p.access(k);
        if get { g += 1; h += hit as u64; }
    }
    Ok((h, g))
}

pub fn run(a: Args) -> Result<(), String> {
    if a.help() {
        println!("{HELP}");
        return Ok(());
    }
    let path = a.get("trace").ok_or("usage: --trace FILE is required (see --help)")?;
    let tr = load(path)?;
    let seed = a.seed()?;
    let caps: Vec<usize> = match a.get("sweep") {
        Some(s) => s.split(',').map(|x| super::parse_count(x).map(|v| v as usize)).collect::<Result<_, _>>()?,
        None => vec![a.count_or("capacity", 0)? as usize],
    };
    if caps.iter().any(|&c| c == 0) { return Err("usage: --capacity N (>0) or --sweep list required".into()); }
    let pol = a.str_or("policy", "lru");
    let pols: Vec<&str> = if pol == "all" { POLICIES.to_vec() } else { vec![pol] };
    println!("trace_ops={} policy capacity gets hits hit_ratio", tr.len());
    for p in pols {
        for &c in &caps {
            let (h, g) = simulate(p, c, &tr, seed)?;
            println!("{p} {c} {g} {h} {:.4}", h as f64 / g.max(1) as f64);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn zipf_trace() -> Vec<(bool, u32)> {
        let mut r = Rng::new(1);
        let w: Vec<f64> = (1..=2000).map(|i| 1.0 / i as f64).collect();
        let tot: f64 = w.iter().sum();
        (0..60000).map(|_| {
            let mut u = r.f64() * tot;
            let mut k = 0;
            while k < 1999 && u > w[k] { u -= w[k]; k += 1; }
            (true, k as u32)
        }).collect()
    }
    #[test]
    fn hit_ratio_grows_with_capacity() {
        let t = zipf_trace();
        for p in POLICIES {
            let mut prev = -1.0;
            for c in [10, 50, 200, 1000] {
                let (h, g) = simulate(p, c, &t, 1).unwrap();
                let r = h as f64 / g as f64;
                assert!(r >= prev - 0.01, "{p} {c} {r} < {prev}");
                prev = r;
            }
        }
    }
    #[test]
    fn lru_basic_and_full_capacity() {
        let t: Vec<_> = [1, 2, 1, 3, 2].iter().map(|&k| (true, k)).collect();
        assert_eq!(simulate("lru", 2, &t, 1).unwrap(), (1, 5)); // 1 hit; 2 evicted before reuse
        for p in POLICIES { assert_eq!(simulate(p, 10, &t, 1).unwrap().0, 2, "{p}"); }
    }
}
