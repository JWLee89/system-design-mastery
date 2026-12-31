//! sdm sim: deterministic simulators (queue, cache, shard, replication, raft). See tools/CONTRACT.md.
//! Everything is deterministic given `--seed` (default 42).
mod cache;
mod queue;
mod raft;
mod replication;
mod shard;

const USAGE: &str = "usage: sdm sim <queue|cache|shard|replication|raft> [options]  (sdm sim <cmd> --help; implemented: all five)";

pub fn run(args: Vec<String>) -> Result<(), String> {
    let Some((cmd, rest)) = args.split_first() else {
        return Err(USAGE.into());
    };
    let a = Args::parse(rest)?;
    match cmd.as_str() {
        "queue" => queue::run(a),
        "cache" => cache::run(a),
        "shard" => shard::run(a),
        "replication" => replication::run(a),
        "raft" => raft::run(a),
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        other => Err(format!("usage: unknown sim subcommand '{other}'. {USAGE}")),
    }
}

// ---------------------------------------------------------------- RNG

/// xoshiro256** seeded through splitmix64.
pub struct Rng {
    s: [u64; 4],
}

pub fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        let mut x = seed;
        let mut s = [0u64; 4];
        for v in s.iter_mut() {
            x = x.wrapping_add(0x9e3779b97f4a7c15);
            *v = mix64(x);
        }
        Rng { s }
    }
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
    /// Uniform in [0, 1).
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
    /// Uniform integer in [0, n). n must be > 0.
    pub fn below(&mut self, n: u64) -> u64 {
        (((self.next_u64() as u128) * (n as u128)) >> 64) as u64
    }
    pub fn exp(&mut self, rate: f64) -> f64 {
        -(1.0 - self.f64()).ln() / rate
    }
    pub fn normal(&mut self) -> f64 {
        let u1 = 1.0 - self.f64();
        let u2 = self.f64();
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
}

// ---------------------------------------------------------------- args

pub struct Args {
    items: Vec<(String, Option<String>)>,
}

impl Args {
    pub fn parse(raw: &[String]) -> Result<Args, String> {
        let mut items = Vec::new();
        let mut i = 0;
        while i < raw.len() {
            let t = &raw[i];
            let Some(name) = t.strip_prefix("--") else {
                return Err(format!("usage: unexpected argument '{t}'"));
            };
            if let Some((k, v)) = name.split_once('=') {
                items.push((k.to_string(), Some(v.to_string())));
            } else if i + 1 < raw.len() && !raw[i + 1].starts_with("--") {
                items.push((name.to_string(), Some(raw[i + 1].clone())));
                i += 1;
            } else {
                items.push((name.to_string(), None));
            }
            i += 1;
        }
        Ok(Args { items })
    }
    pub fn flag(&self, k: &str) -> bool {
        self.items.iter().any(|(n, v)| n == k && v.as_deref().map(|s| s != "false" && s != "off" && s != "0").unwrap_or(true))
    }
    pub fn get(&self, k: &str) -> Option<&str> {
        self.items.iter().rev().find(|(n, _)| n == k).and_then(|(_, v)| v.as_deref())
    }
    pub fn all(&self, k: &str) -> Vec<&str> {
        self.items.iter().filter(|(n, _)| n == k).filter_map(|(_, v)| v.as_deref()).collect()
    }
    pub fn str_or<'a>(&'a self, k: &str, d: &'a str) -> &'a str {
        self.get(k).unwrap_or(d)
    }
    pub fn f64_or(&self, k: &str, d: f64) -> Result<f64, String> {
        match self.get(k) {
            None => Ok(d),
            Some(s) => s.parse::<f64>().map_err(|_| format!("usage: --{k} expects a number, got '{s}'")),
        }
    }
    pub fn req_f64(&self, k: &str) -> Result<f64, String> {
        match self.get(k) {
            None => Err(format!("usage: --{k} is required")),
            Some(_) => self.f64_or(k, 0.0),
        }
    }
    pub fn count_or(&self, k: &str, d: u64) -> Result<u64, String> {
        match self.get(k) {
            None => Ok(d),
            Some(s) => parse_count(s).map_err(|e| format!("usage: --{k}: {e}")),
        }
    }
    pub fn dur_or(&self, k: &str, d: f64) -> Result<f64, String> {
        match self.get(k) {
            None => Ok(d),
            Some(s) => parse_duration(s).map_err(|e| format!("usage: --{k}: {e}")),
        }
    }
    pub fn seed(&self) -> Result<u64, String> {
        self.count_or("seed", 42)
    }
    pub fn help(&self) -> bool {
        self.flag("help") || self.flag("h")
    }
}

/// "5m" = 5 million (sizes), "100k", "2b", plain integers, and "1e6".
pub fn parse_count(s: &str) -> Result<u64, String> {
    let s = s.trim().replace('_', "");
    let (num, mult) = match s.chars().last() {
        Some('k') | Some('K') => (&s[..s.len() - 1], 1_000f64),
        Some('m') | Some('M') => (&s[..s.len() - 1], 1_000_000f64),
        Some('b') | Some('B') => (&s[..s.len() - 1], 1_000_000_000f64),
        _ => (&s[..], 1f64),
    };
    let v: f64 = num.parse().map_err(|_| format!("bad count '{s}'"))?;
    if v < 0.0 {
        return Err(format!("negative count '{s}'"));
    }
    Ok((v * mult).round() as u64)
}

/// Durations in seconds: "500ms", "30s", "5m", "2h", "1.5s", or a bare number of seconds.
pub fn parse_duration(s: &str) -> Result<f64, String> {
    let s = s.trim();
    let (num, mult) = if let Some(x) = s.strip_suffix("ms") {
        (x, 0.001)
    } else if let Some(x) = s.strip_suffix("us") {
        (x, 1e-6)
    } else if let Some(x) = s.strip_suffix('s') {
        (x, 1.0)
    } else if let Some(x) = s.strip_suffix('m') {
        (x, 60.0)
    } else if let Some(x) = s.strip_suffix('h') {
        (x, 3600.0)
    } else {
        (s, 1.0)
    };
    let v: f64 = num.parse().map_err(|_| format!("bad duration '{s}'"))?;
    if v < 0.0 {
        return Err(format!("negative duration '{s}'"));
    }
    Ok(v * mult)
}

/// Value p-th percentile (0..=100) of an ascending-sorted slice (nearest-rank).
pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}
