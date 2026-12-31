//! Tiny flag parser shared by `load` and `backend`: every flag takes exactly one value
//! (`--flag value` or `--flag=value`); repeatable flags keep all values.
use std::collections::HashMap;
use std::time::Duration;

#[derive(Debug)]
pub struct Args {
    m: HashMap<String, Vec<String>>,
}

impl Args {
    pub fn parse(args: &[String], known: &[&str]) -> Result<Args, String> {
        let mut m: HashMap<String, Vec<String>> = HashMap::new();
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            let Some(flag) = a.strip_prefix("--") else {
                return Err(format!("usage: unexpected argument '{a}'"));
            };
            let (name, val) = match flag.split_once('=') {
                Some((n, v)) => (n.to_string(), v.to_string()),
                None => {
                    i += 1;
                    let v = args.get(i).ok_or_else(|| format!("usage: flag --{flag} needs a value"))?;
                    (flag.to_string(), v.clone())
                }
            };
            if !known.contains(&name.as_str()) {
                return Err(format!("usage: unknown flag --{name}"));
            }
            m.entry(name).or_default().push(val);
            i += 1;
        }
        Ok(Args { m })
    }
    pub fn get(&self, k: &str) -> Option<&str> {
        self.m.get(k).and_then(|v| v.last()).map(|s| s.as_str())
    }
    pub fn all(&self, k: &str) -> &[String] {
        self.m.get(k).map(|v| v.as_slice()).unwrap_or(&[])
    }
    pub fn num<T: std::str::FromStr>(&self, k: &str) -> Result<Option<T>, String> {
        match self.get(k) {
            None => Ok(None),
            Some(s) => s.parse::<T>().map(Some).map_err(|_| format!("usage: bad value '{s}' for --{k}")),
        }
    }
    pub fn count(&self, k: &str) -> Result<Option<f64>, String> {
        match self.get(k) {
            None => Ok(None),
            Some(s) => parse_count(s).map(Some).map_err(|e| format!("usage: --{k}: {e}")),
        }
    }
    pub fn duration(&self, k: &str) -> Result<Option<Duration>, String> {
        match self.get(k) {
            None => Ok(None),
            Some(s) => parse_duration(s).map(Some).map_err(|e| format!("usage: --{k}: {e}")),
        }
    }
}

/// `500ms`, `30s`, `5m`, `1h`, `250us`, `1.5s`. A bare `0` is allowed.
pub fn parse_duration(s: &str) -> Result<Duration, String> {
    let s = s.trim();
    if s == "0" {
        return Ok(Duration::ZERO);
    }
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).ok_or_else(|| format!("duration '{s}' needs a unit (ms, s, m, h)"))?;
    let (num, unit) = s.split_at(split);
    let v: f64 = num.parse().map_err(|_| format!("bad duration '{s}'"))?;
    let secs = match unit {
        "us" => v / 1e6,
        "ms" => v / 1e3,
        "s" => v,
        "m" => v * 60.0,
        "h" => v * 3600.0,
        _ => return Err(format!("bad duration unit in '{s}'")),
    };
    if !(secs >= 0.0 && secs.is_finite()) {
        return Err(format!("bad duration '{s}'"));
    }
    Ok(Duration::from_secs_f64(secs))
}

/// `1500`, `5k`, `2m`, `1b`, `1.5k`.
pub fn parse_count(s: &str) -> Result<f64, String> {
    let s = s.trim();
    let (num, mult) = match s.chars().last() {
        Some('k') | Some('K') => (&s[..s.len() - 1], 1e3),
        Some('m') | Some('M') => (&s[..s.len() - 1], 1e6),
        Some('b') | Some('B') => (&s[..s.len() - 1], 1e9),
        _ => (s, 1.0),
    };
    let v: f64 = num.parse().map_err(|_| format!("bad number '{s}'"))?;
    if !(v >= 0.0 && v.is_finite()) {
        return Err(format!("bad number '{s}'"));
    }
    Ok(v * mult)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn durations() {
        assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_duration("5m").unwrap(), Duration::from_secs(300));
        assert_eq!(parse_duration("1.5s").unwrap(), Duration::from_millis(1500));
        assert!(parse_duration("10").is_err());
        assert!(parse_duration("x").is_err());
    }
    #[test]
    fn counts() {
        assert_eq!(parse_count("5k").unwrap(), 5000.0);
        assert_eq!(parse_count("1.5m").unwrap(), 1_500_000.0);
        assert_eq!(parse_count("20").unwrap(), 20.0);
    }
    #[test]
    fn flags() {
        let a: Vec<String> = ["--rps", "5", "--header=A: b", "--header", "C: d"].iter().map(|s| s.to_string()).collect();
        let p = Args::parse(&a, &["rps", "header"]).unwrap();
        assert_eq!(p.get("rps"), Some("5"));
        assert_eq!(p.all("header").len(), 2);
        assert!(Args::parse(&a, &["rps"]).unwrap_err().starts_with("usage"));
    }
}
