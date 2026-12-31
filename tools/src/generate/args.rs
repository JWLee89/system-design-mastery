//! Shared CLI argument parsing and unit parsing (sizes, durations, timestamps).
//! Errors that are the caller's fault start with "usage" so `main` exits with code 2.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

pub struct Args {
    flags: HashMap<String, Vec<String>>,
    pub positional: Vec<String>,
    used: RefCell<HashSet<String>>,
}

impl Args {
    /// `bools` lists flags that take no value (e.g. "header").
    pub fn parse(args: &[String], bools: &[&str]) -> Result<Args, String> {
        let mut flags: HashMap<String, Vec<String>> = HashMap::new();
        let mut positional = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if a == "-" {
                positional.push(a.clone());
            } else if let Some(rest) = a.strip_prefix("--") {
                if let Some((k, v)) = rest.split_once('=') {
                    flags.entry(k.to_string()).or_default().push(v.to_string());
                } else if bools.contains(&rest) || rest == "help" {
                    flags.entry(rest.to_string()).or_default().push("true".into());
                } else {
                    i += 1;
                    let v = args.get(i).ok_or_else(|| format!("usage: flag --{rest} needs a value"))?;
                    flags.entry(rest.to_string()).or_default().push(v.clone());
                }
            } else if a == "-h" {
                flags.entry("help".into()).or_default().push("true".into());
            } else {
                positional.push(a.clone());
            }
            i += 1;
        }
        Ok(Args { flags, positional, used: Default::default() })
    }

    pub fn has(&self, k: &str) -> bool {
        self.used.borrow_mut().insert(k.to_string());
        self.flags.contains_key(k)
    }
    pub fn str(&self, k: &str) -> Option<&str> {
        self.used.borrow_mut().insert(k.to_string());
        self.flags.get(k).and_then(|v| v.last()).map(|s| s.as_str())
    }
    pub fn all(&self, k: &str) -> Vec<&str> {
        self.used.borrow_mut().insert(k.to_string());
        self.flags.get(k).map(|v| v.iter().map(|s| s.as_str()).collect()).unwrap_or_default()
    }
    pub fn count(&self, k: &str, default: u64) -> Result<u64, String> {
        match self.str(k) {
            Some(s) => parse_count(s).map_err(|e| format!("usage: --{k}: {e}")),
            None => Ok(default),
        }
    }
    pub fn opt_count(&self, k: &str) -> Result<Option<u64>, String> {
        match self.str(k) {
            Some(s) => parse_count(s).map(Some).map_err(|e| format!("usage: --{k}: {e}")),
            None => Ok(None),
        }
    }
    pub fn f64(&self, k: &str, default: f64) -> Result<f64, String> {
        match self.str(k) {
            Some(s) => s.parse().map_err(|_| format!("usage: --{k}: not a number: {s}")),
            None => Ok(default),
        }
    }
    pub fn duration_ms(&self, k: &str, default_ms: u64) -> Result<u64, String> {
        match self.str(k) {
            Some(s) => parse_duration_ms(s).map_err(|e| format!("usage: --{k}: {e}")),
            None => Ok(default_ms),
        }
    }
    pub fn time(&self, k: &str, default: &str) -> Result<i64, String> {
        let s = self.str(k).unwrap_or(default);
        parse_time(s).map_err(|e| format!("usage: --{k}: {e}"))
    }
    /// Error out on any flag that no code asked about (typo protection). Call last.
    pub fn finish(&self) -> Result<(), String> {
        let used = self.used.borrow();
        let mut bad: Vec<&String> = self.flags.keys().filter(|k| !used.contains(*k)).collect();
        bad.sort();
        if let Some(k) = bad.first() {
            return Err(format!("usage: unknown flag --{k}"));
        }
        Ok(())
    }
}

/// "5m" = 5_000_000, "10k", "2b", "1.5m", "1_000", plain integers. Decimals allowed with a suffix.
pub fn parse_count(s: &str) -> Result<u64, String> {
    let t: String = s.trim().chars().filter(|c| *c != '_' && *c != ',').collect();
    let (num, mult) = match t.chars().last() {
        Some('k' | 'K') => (&t[..t.len() - 1], 1_000f64),
        Some('m' | 'M') => (&t[..t.len() - 1], 1_000_000f64),
        Some('b' | 'B') => (&t[..t.len() - 1], 1_000_000_000f64),
        Some(_) => (&t[..], 1f64),
        None => return Err("empty number".into()),
    };
    if mult == 1.0 {
        return num.parse::<u64>().map_err(|_| format!("bad number '{s}'"));
    }
    let v: f64 = num.parse().map_err(|_| format!("bad number '{s}'"))?;
    if !(v >= 0.0) || !v.is_finite() {
        return Err(format!("bad number '{s}'"));
    }
    Ok((v * mult).round() as u64)
}

/// "500ms", "30s", "5m", "2h", "1d", bare number = seconds. Returns milliseconds.
pub fn parse_duration_ms(s: &str) -> Result<u64, String> {
    let t = s.trim();
    let split = t.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let v: f64 = num.parse().map_err(|_| format!("bad duration '{s}'"))?;
    let mult = match unit {
        "ms" => 1.0,
        "" | "s" => 1_000.0,
        "m" => 60_000.0,
        "h" => 3_600_000.0,
        "d" => 86_400_000.0,
        _ => return Err(format!("bad duration unit in '{s}' (use ms, s, m, h, d)")),
    };
    Ok((v * mult).round() as u64)
}

/// "YYYY-MM-DD" or "YYYY-MM-DDTHH:MM:SS[Z]" -> epoch seconds (UTC).
pub fn parse_time(s: &str) -> Result<i64, String> {
    let bad = || format!("bad timestamp '{s}' (want YYYY-MM-DD or YYYY-MM-DDTHH:MM:SSZ)");
    let t = s.trim().trim_end_matches('Z');
    let (d, tm) = match t.split_once(['T', ' ']) {
        Some((d, tm)) => (d, tm),
        None => (t, "00:00:00"),
    };
    let dp: Vec<i64> = d.split('-').map(|x| x.parse().map_err(|_| bad())).collect::<Result<_, _>>()?;
    let tp: Vec<i64> = tm.split(':').map(|x| x.parse().map_err(|_| bad())).collect::<Result<_, _>>()?;
    if dp.len() != 3 || tp.len() != 3 || !(1..=12).contains(&dp[1]) || !(1..=31).contains(&dp[2]) {
        return Err(bad());
    }
    Ok(days_from_civil(dp[0], dp[1], dp[2]) * 86_400 + tp[0] * 3600 + tp[1] * 60 + tp[2])
}

/// Howard Hinnant's days-from-civil (proleptic Gregorian), days since 1970-01-01.
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Format epoch milliseconds as `YYYY-MM-DDTHH:MM:SS[.mmm]Z` into `out` (24 bytes max). Returns len.
pub fn fmt_ts(epoch_ms: i64, with_ms: bool, out: &mut [u8; 24]) -> usize {
    let secs = epoch_ms.div_euclid(1000);
    let ms = epoch_ms.rem_euclid(1000) as u32;
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400) as u32;
    let (y, m, d) = civil_from_days(days);
    let y = y.clamp(0, 9999) as u32;
    let two = |o: &mut [u8; 24], i: usize, v: u32| {
        o[i] = b'0' + (v / 10) as u8;
        o[i + 1] = b'0' + (v % 10) as u8;
    };
    two(out, 0, y / 100);
    two(out, 2, y % 100);
    out[4] = b'-';
    two(out, 5, m);
    out[7] = b'-';
    two(out, 8, d);
    out[10] = b'T';
    two(out, 11, sod / 3600);
    out[13] = b':';
    two(out, 14, (sod / 60) % 60);
    out[16] = b':';
    two(out, 17, sod % 60);
    let mut n = 19;
    if with_ms {
        out[n] = b'.';
        out[n + 1] = b'0' + (ms / 100) as u8;
        out[n + 2] = b'0' + ((ms / 10) % 10) as u8;
        out[n + 3] = b'0' + (ms % 10) as u8;
        n += 4;
    }
    out[n] = b'Z';
    n + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts() {
        assert_eq!(parse_count("5m").unwrap(), 5_000_000);
        assert_eq!(parse_count("1.5k").unwrap(), 1500);
        assert_eq!(parse_count("42").unwrap(), 42);
        assert_eq!(parse_count("2b").unwrap(), 2_000_000_000);
        assert!(parse_count("x").is_err());
    }
    #[test]
    fn durations() {
        assert_eq!(parse_duration_ms("500ms").unwrap(), 500);
        assert_eq!(parse_duration_ms("30s").unwrap(), 30_000);
        assert_eq!(parse_duration_ms("5m").unwrap(), 300_000);
        assert_eq!(parse_duration_ms("1.5s").unwrap(), 1500);
        assert!(parse_duration_ms("5q").is_err());
    }
    #[test]
    fn time_roundtrip() {
        let t = parse_time("2020-02-29T12:34:56Z").unwrap();
        assert_eq!(t, 1_582_979_696);
        let mut b = [0u8; 24];
        let n = fmt_ts(t * 1000 + 7, true, &mut b);
        assert_eq!(std::str::from_utf8(&b[..n]).unwrap(), "2020-02-29T12:34:56.007Z");
        let n = fmt_ts(0, false, &mut b);
        assert_eq!(std::str::from_utf8(&b[..n]).unwrap(), "1970-01-01T00:00:00Z");
    }
}
