//! `sdm util`: histogram, checksum, wait-http, tail-lat. See CONTRACT.md.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

const HELP: &str = "usage: sdm util <histogram|checksum|wait-http|tail-lat> ...
  histogram FILE|-            one number per line -> count,min,mean,p50,p90,p99,p999,max
  checksum FILE|- [--skip-header]   order-independent: xor of per-row 64-bit hashes + row count
  wait-http URL [--timeout 30s] [--interval 200ms]   block until URL returns 2xx (exit 1 on timeout)
  tail-lat [FILE|-] [--window 1s]   reads `sdm load --out` JSON lines ({\"t_ms\":..,\"latency_ms\":..})";

pub fn run(args: Vec<String>) -> Result<(), String> {
    let Some((sub, rest)) = args.split_first() else {
        eprintln!("{HELP}");
        return Err("usage: missing util subcommand".into());
    };
    if rest.iter().any(|a| a == "--help" || a == "-h") || matches!(sub.as_str(), "--help" | "-h" | "help") {
        println!("{HELP}");
        return Ok(());
    }
    let (pos, flags) = split(rest)?;
    match sub.as_str() {
        "histogram" => histogram(&pos, &flags),
        "checksum" => checksum(&pos, &flags),
        "wait-http" => wait_http(&pos, &flags),
        "tail-lat" => tail_lat(&pos, &flags),
        o => Err(format!("usage: unknown util subcommand '{o}'")),
    }
}

fn split(rest: &[String]) -> Result<(Vec<String>, Vec<(String, String)>), String> {
    let (mut pos, mut fl) = (vec![], vec![]);
    let mut i = 0;
    while i < rest.len() {
        let a = &rest[i];
        if let Some(k) = a.strip_prefix("--") {
            if let Some((k, v)) = k.split_once('=') {
                fl.push((k.to_string(), v.to_string()));
            } else if k == "skip-header" {
                fl.push((k.to_string(), "true".into()));
            } else {
                i += 1;
                fl.push((k.to_string(), rest.get(i).ok_or(format!("usage: --{k} needs a value"))?.clone()));
            }
        } else {
            pos.push(a.clone());
        }
        i += 1;
    }
    Ok((pos, fl))
}

fn flag<'a>(f: &'a [(String, String)], k: &str) -> Option<&'a str> {
    f.iter().rev().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
}

fn dur_flag(f: &[(String, String)], k: &str, default_ms: u64) -> Result<u64, String> {
    match flag(f, k) {
        Some(s) => crate::generate::parse_duration_ms(s).map_err(|e| format!("usage: --{k}: {e}")),
        None => Ok(default_ms),
    }
}

fn open(pos: &[String]) -> Result<Box<dyn BufRead>, String> {
    match pos.first().map(|s| s.as_str()) {
        None | Some("-") => Ok(Box::new(BufReader::with_capacity(1 << 16, std::io::stdin().lock()))),
        Some(p) => Ok(Box::new(BufReader::with_capacity(1 << 16, std::fs::File::open(p).map_err(|e| format!("cannot open {p}: {e}"))?))),
    }
}

fn pct(sorted: &[f64], q: f64) -> f64 {
    let i = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[i - 1]
}

fn summarize(v: &mut Vec<f64>) -> String {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    format!(
        "count={} min={} mean={:.3} p50={} p90={} p99={} p999={} max={}",
        v.len(), v[0], mean, pct(v, 0.5), pct(v, 0.9), pct(v, 0.99), pct(v, 0.999), v[v.len() - 1]
    )
}

fn histogram(pos: &[String], _f: &[(String, String)]) -> Result<(), String> {
    let mut v = Vec::new();
    for line in open(pos)?.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        v.push(t.parse::<f64>().map_err(|_| format!("not a number: '{t}'"))?);
    }
    if v.is_empty() {
        return Err("no input numbers".into());
    }
    println!("{}", summarize(&mut v));
    Ok(())
}

fn row_hash(b: &[u8]) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for &c in b {
        h = (h ^ c as u64).wrapping_mul(0x0000_0100_0000_01B3);
    }
    h ^= h >> 32;
    h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^ (h >> 29)
}

pub(crate) fn checksum_reader(mut r: impl BufRead, skip_header: bool) -> Result<(u64, u64), String> {
    let (mut x, mut n) = (0u64, 0u64);
    let mut buf = Vec::new();
    let mut first = true;
    loop {
        buf.clear();
        if r.read_until(b'\n', &mut buf).map_err(|e| e.to_string())? == 0 {
            break;
        }
        while matches!(buf.last(), Some(b'\n' | b'\r')) {
            buf.pop();
        }
        if first && skip_header {
            first = false;
            continue;
        }
        first = false;
        x ^= row_hash(&buf);
        n += 1;
    }
    Ok((x, n))
}

fn checksum(pos: &[String], f: &[(String, String)]) -> Result<(), String> {
    let (x, n) = checksum_reader(open(pos)?, flag(f, "skip-header").is_some())?;
    println!("rows={n} checksum={x:016x}");
    Ok(())
}

fn http_status(host: &str, port: u16, path: &str, to: Duration) -> Result<u16, String> {
    let addr = (host, port).to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?;
    let mut s = TcpStream::connect_timeout(&addr, to).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(to));
    let _ = s.set_write_timeout(Some(to));
    write!(s, "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").map_err(|e| e.to_string())?;
    let mut head = [0u8; 32];
    let mut got = 0;
    while got < 12 {
        let n = s.read(&mut head[got..]).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        got += n;
    }
    std::str::from_utf8(&head[..got]).ok().and_then(|h| h.split(' ').nth(1)).and_then(|c| c.parse().ok()).ok_or("bad response".into())
}

fn wait_http(pos: &[String], f: &[(String, String)]) -> Result<(), String> {
    let url = pos.first().ok_or("usage: wait-http URL [--timeout 30s]")?;
    let rest = url.strip_prefix("http://").ok_or("usage: only http:// URLs are supported")?;
    let (hp, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match hp.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().map_err(|_| "usage: bad port")?),
        None => (hp, 80),
    };
    let timeout = Duration::from_millis(dur_flag(f, "timeout", 30_000)?);
    let every = Duration::from_millis(dur_flag(f, "interval", 200)?);
    let start = Instant::now();
    loop {
        let left = timeout.saturating_sub(start.elapsed());
        match http_status(host, port, path, left.clamp(Duration::from_millis(50), Duration::from_secs(2))) {
            Ok(c) if (200..300).contains(&c) => return Ok(()),
            r if start.elapsed() >= timeout => return Err(format!("timed out after {:?} waiting for {url} (last: {r:?})", timeout)),
            _ => std::thread::sleep(every),
        }
    }
}

/// Find `"key":<number>` in a JSON line.
fn json_num(line: &str, key: &str) -> Option<f64> {
    let pat = format!("\"{key}\":");
    let i = line.find(&pat)? + pat.len();
    let s = line[i..].trim_start();
    let end = s.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | 'e' | 'E' | '+'))).unwrap_or(s.len());
    s[..end].parse().ok()
}

fn tail_lat(pos: &[String], f: &[(String, String)]) -> Result<(), String> {
    let win = dur_flag(f, "window", 1000)?.max(1) as f64;
    let mut cur = i64::MIN;
    let mut v: Vec<f64> = Vec::new();
    println!("window_start_ms,count,p50,p90,p99,p999,max");
    let flush = |w: i64, v: &mut Vec<f64>| {
        if v.is_empty() {
            return;
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("{},{},{},{},{},{},{}", w, v.len(), pct(v, 0.5), pct(v, 0.9), pct(v, 0.99), pct(v, 0.999), v[v.len() - 1]);
        v.clear();
    };
    for line in open(pos)?.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let (Some(t), Some(l)) = (json_num(&line, "t_ms"), json_num(&line, "latency_ms")) else { continue };
        let w = ((t / win).floor() * win) as i64;
        if w != cur {
            flush(cur, &mut v);
            cur = w;
        }
        v.push(l);
    }
    flush(cur, &mut v);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checksum_is_order_independent() {
        let a = checksum_reader("a,1\nb,2\nc,3\n".as_bytes(), false).unwrap();
        let b = checksum_reader("c,3\r\na,1\nb,2".as_bytes(), false).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.1, 3);
        assert_ne!(a.0, checksum_reader("a,1\nb,2\nc,4\n".as_bytes(), false).unwrap().0);
        assert_eq!(checksum_reader("h\na,1\n".as_bytes(), true).unwrap().1, 1);
    }
    #[test]
    fn percentiles() {
        let mut v: Vec<f64> = (1..=100).map(|x| x as f64).collect();
        assert!(summarize(&mut v).contains("p50=50 p90=90 p99=99"));
    }
    #[test]
    fn json() {
        assert_eq!(json_num("{\"t_ms\":12.5,\"latency_ms\":3}", "latency_ms"), Some(3.0));
        assert_eq!(json_num("{\"t_ms\":12.5}", "t_ms"), Some(12.5));
    }
}
