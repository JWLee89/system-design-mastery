//! Rate profiles, trace parsing, request specs and a tiny PRNG.
use super::args::{parse_count, parse_duration};
use std::io::BufRead;

#[derive(Clone, Debug)]
pub struct Profile {
    pts: Vec<(f64, f64)>, // (seconds, rps), sorted by time
}

impl Profile {
    pub fn constant(rps: f64) -> Profile {
        Profile { pts: vec![(0.0, rps)] }
    }
    /// `"0s:100,30s:500,60s:100"`: piecewise-linear between points; flat before the first and after the last.
    pub fn parse(s: &str) -> Result<Profile, String> {
        let mut pts = Vec::new();
        for part in s.split(',') {
            let (t, r) = part.split_once(':').ok_or_else(|| format!("bad profile point '{part}' (want TIME:RPS)"))?;
            pts.push((parse_duration(t.trim())?.as_secs_f64(), parse_count(r.trim())?));
        }
        if pts.is_empty() {
            return Err("empty rps profile".into());
        }
        if pts.windows(2).any(|w| w[1].0 < w[0].0) {
            return Err("rps profile times must be non-decreasing".into());
        }
        Ok(Profile { pts })
    }
    pub fn rate_at(&self, t: f64) -> f64 {
        let p = &self.pts;
        if t <= p[0].0 {
            return p[0].1;
        }
        for w in p.windows(2) {
            if t < w[1].0 {
                let f = (t - w[0].0) / (w[1].0 - w[0].0);
                return w[0].1 + (w[1].1 - w[0].1) * f;
            }
        }
        p[p.len() - 1].1
    }
    pub fn end(&self) -> f64 {
        self.pts[self.pts.len() - 1].0
    }
    pub fn describe(&self) -> String {
        if self.pts.len() == 1 {
            format!("constant {} rps", self.pts[0].1)
        } else {
            let v: Vec<String> = self.pts.iter().map(|(t, r)| format!("{t}s:{r}")).collect();
            format!("profile {}", v.join(","))
        }
    }
}

/// One concrete request shape. `body_len` is set for trace entries (body of that many bytes).
#[derive(Clone, Debug)]
pub struct ReqSpec {
    pub method: String,
    pub path: String,
    pub body_len: Option<usize>,
    pub user: Option<String>,
}

pub fn read_paths(file: &str, method: &str) -> Result<Vec<ReqSpec>, String> {
    let f = std::fs::File::open(file).map_err(|e| format!("{file}: {e}"))?;
    let mut v = Vec::new();
    for line in std::io::BufReader::new(f).lines() {
        let line = line.map_err(|e| format!("{file}: {e}"))?;
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let path = if l.starts_with('/') { l.to_string() } else { format!("/{l}") };
        v.push(ReqSpec { method: method.to_string(), path, body_len: None, user: None });
    }
    if v.is_empty() {
        return Err(format!("{file}: no paths"));
    }
    Ok(v)
}

/// Parses `ts_offset_ms,method,path,body_len,user_id` (an optional header line is skipped).
/// Returns (offset_seconds, spec) sorted by offset.
pub fn read_trace(file: &str) -> Result<Vec<(f64, ReqSpec)>, String> {
    let f = std::fs::File::open(file).map_err(|e| format!("{file}: {e}"))?;
    let mut v = Vec::new();
    for (ln, line) in std::io::BufReader::new(f).lines().enumerate() {
        let line = line.map_err(|e| format!("{file}: {e}"))?;
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let mut it = l.splitn(5, ',');
        let ts = it.next().unwrap_or("");
        let Ok(ms) = ts.trim().parse::<f64>() else {
            if ln == 0 {
                continue;
            }
            return Err(format!("{file}:{}: bad ts_offset_ms '{ts}'", ln + 1));
        };
        let method = it.next().unwrap_or("GET").trim().to_uppercase();
        let path = it.next().ok_or_else(|| format!("{file}:{}: missing path", ln + 1))?.trim().to_string();
        let body_len = it.next().and_then(|s| s.trim().parse::<usize>().ok()).filter(|n| *n > 0);
        let user = it.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        v.push((ms / 1000.0, ReqSpec { method, path, body_len, user }));
    }
    if v.is_empty() {
        return Err(format!("{file}: empty trace"));
    }
    v.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    Ok(v)
}

/// splitmix64
pub struct Rng(pub u64);
impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// uniform in (0,1)
    pub fn f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_interpolates() {
        let p = Profile::parse("0s:100,10s:500,20s:100").unwrap();
        assert_eq!(p.rate_at(0.0), 100.0);
        assert!((p.rate_at(5.0) - 300.0).abs() < 1e-9);
        assert!((p.rate_at(10.0) - 500.0).abs() < 1e-9);
        assert!((p.rate_at(15.0) - 300.0).abs() < 1e-9);
        assert_eq!(p.rate_at(99.0), 100.0);
        assert_eq!(p.end(), 20.0);
        assert!(Profile::parse("10s:1,5s:2").is_err());
        assert!(Profile::parse("bogus").is_err());
    }
}
