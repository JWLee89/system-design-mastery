//! `sdm util`: histogram, checksum, wait-http, tail-lat. See CONTRACT.md.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

const HELP: &str = "usage: sdm util <histogram|checksum|wait-http|tail-lat|slo|burn> ...
  histogram FILE|-            one number per line -> count,min,mean,p50,p90,p99,p999,max
  checksum FILE|- [--skip-header] [--columns N,M]   (1-based CSV columns, subset hashed in the listed order-independent set)   order-independent: xor of per-row 64-bit hashes + row count
  wait-http URL [--timeout 30s] [--interval 200ms]   block until URL returns 2xx (exit 1 on timeout)
  tail-lat [FILE|-] [--window 1s]   reads `sdm load --out` JSON lines ({\"t_ms\":..,\"latency_ms\":..})
  slo [FILE|-] [--latency-ms T] [--good-status 2xx|200|5xx..] [--target 0.999]   FILE = load --out JSON lines or one latency per line; prints sli + error-budget consumed
  burn --slo 0.999|99.9 (--error-ratio E | --file F [--interval 1m]) [--window 30d]   burn rate, time-to-exhaust, 1h/6h fast(14.4)/slow(6) alert verdicts";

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
        "slo" => slo(&pos, &flags),
        "burn" => burn(&flags),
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

pub(crate) fn checksum_reader(r: impl BufRead, skip_header: bool) -> Result<(u64, u64), String> {
    checksum_cols(r, skip_header, &[])
}

/// `cols` are 1-based CSV column numbers (sorted, so `--columns 3,1` == `1,3`); empty = whole row.
pub(crate) fn checksum_cols(mut r: impl BufRead, skip_header: bool, cols: &[usize]) -> Result<(u64, u64), String> {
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
        if cols.is_empty() {
            x ^= row_hash(&buf);
        } else {
            let line = String::from_utf8_lossy(&buf);
            let f: Vec<&str> = line.split(',').collect();
            let mut k = Vec::new();
            for &c in cols {
                k.extend_from_slice(f.get(c - 1).ok_or_else(|| format!("row {} has no column {c}", n + 1))?.as_bytes());
                k.push(b',');
            }
            x ^= row_hash(&k);
        }
        n += 1;
    }
    Ok((x, n))
}

fn checksum(pos: &[String], f: &[(String, String)]) -> Result<(), String> {
    let mut cols: Vec<usize> = match flag(f, "columns") {
        Some(c) => c.split(',').map(|x| x.trim().parse().ok().filter(|&n| n > 0).ok_or(format!("usage: bad --columns '{c}' (1-based, comma separated)"))).collect::<Result<_, _>>()?,
        None => vec![],
    };
    cols.sort_unstable();
    cols.dedup();
    let (x, n) = checksum_cols(open(pos)?, flag(f, "skip-header").is_some(), &cols)?;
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

fn json_str<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\":\"");
    let i = line.find(&pat)? + pat.len();
    Some(&line[i..i + line[i..].find('"')?])
}

fn status_ok(spec: &str, code: f64) -> bool {
    let c = code as u32;
    match spec.strip_suffix("xx").and_then(|d| d.parse::<u32>().ok()) {
        Some(d) => c / 100 == d,
        None => spec.split(',').any(|x| x.parse::<u32>() == Ok(c)),
    }
}

fn slo_target(s: &str) -> Result<f64, String> {
    let v: f64 = s.parse().map_err(|_| format!("usage: bad slo '{s}'"))?;
    let v = if v > 1.0 { v / 100.0 } else { v };
    if v <= 0.0 || v >= 1.0 { return Err("usage: slo must be in (0,1) or (0,100)".into()); }
    Ok(v)
}

fn slo(pos: &[String], f: &[(String, String)]) -> Result<(), String> {
    let lat: Option<f64> = flag(f, "latency-ms").map(|s| s.parse().map_err(|_| "usage: bad --latency-ms")).transpose()?;
    let gs = flag(f, "good-status").unwrap_or("2xx");
    let target = slo_target(flag(f, "target").unwrap_or("0.999"))?;
    let (mut good, mut total, mut bad_lat, mut bad_st) = (0u64, 0u64, 0u64, 0u64);
    for line in open(pos)?.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let t = line.trim();
        if t.is_empty() || t.contains("\"warmup\":true") { continue; }
        let (l, st) = if t.starts_with('{') {
            let Some(l) = json_num(t, "latency_ms") else { continue };
            (l, json_num(t, "status").unwrap_or(0.0))
        } else {
            (t.parse::<f64>().map_err(|_| format!("not a number: '{t}'"))?, 200.0)
        };
        total += 1;
        let sok = status_ok(gs, st) && json_str(t, "error").is_none_or(|e| e.is_empty());
        let lok = lat.is_none_or(|m| l <= m);
        if !sok { bad_st += 1 } else if !lok { bad_lat += 1 } else { good += 1 }
    }
    if total == 0 { return Err("no input requests".into()); }
    let sli = good as f64 / total as f64;
    let burn = (1.0 - sli) / (1.0 - target);
    println!("total={total} good={good} bad_status={bad_st} bad_latency={bad_lat}");
    println!("sli={sli:.6} target={target} budget_consumed={:.1}% burn_rate={burn:.2} met={}", burn * 100.0, sli >= target);
    Ok(())
}

fn burn(f: &[(String, String)]) -> Result<(), String> {
    let target = slo_target(flag(f, "slo").ok_or("usage: burn needs --slo")?)?;
    let win = dur_flag(f, "window", 30 * 86_400_000)? as f64;
    let b = 1.0 - target;
    let rep = |name: &str, e: f64, thr: f64| {
        let r = e / b;
        let tte = if r > 0.0 { fmt_ms(win / r) } else { "never".into() };
        println!("{name}: error_ratio={e:.6} burn_rate={r:.2} time_to_exhaust={tte} alert={}", if r >= thr { "FIRE" } else { "ok" });
    };
    let (e1, e6, mx);
    if let Some(e) = flag(f, "error-ratio") {
        let e: f64 = e.parse().map_err(|_| "usage: bad --error-ratio")?;
        (e1, e6, mx) = (e, e, e);
    } else if let Some(p) = flag(f, "file") {
        let iv = dur_flag(f, "interval", 60_000)?.max(1) as f64;
        let v: Vec<f64> = std::fs::read_to_string(p).map_err(|e| format!("cannot open {p}: {e}"))?
            .lines().filter_map(|l| l.trim().parse().ok()).collect();
        if v.is_empty() { return Err("no input ratios".into()); }
        let tail = |ms: f64| { let n = ((ms / iv).ceil() as usize).clamp(1, v.len()); v[v.len() - n..].iter().sum::<f64>() / n as f64 };
        (e1, e6, mx) = (tail(3_600_000.0), tail(21_600_000.0), v.iter().cloned().fold(0.0, f64::max));
        println!("intervals={} mean_error_ratio={:.6} max_interval_ratio={mx:.6}", v.len(), v.iter().sum::<f64>() / v.len() as f64);
    } else { return Err("usage: burn needs --error-ratio E or --file F".into()); }
    let _ = mx;
    println!("slo={target:.5} error_budget={b:.6} window={}", fmt_ms(win));
    rep("overall(now)", e1, f64::INFINITY);
    rep("fast(1h, page>=14.4x)", e1, 14.4);
    rep("slow(6h, ticket>=6x)", e6, 6.0);
    Ok(())
}

fn fmt_ms(ms: f64) -> String {
    let h = ms / 3_600_000.0;
    if h >= 48.0 { format!("{:.1}d", h / 24.0) } else if h >= 1.0 { format!("{h:.1}h") } else { format!("{:.1}m", ms / 60_000.0) }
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
        let c = |t: &str, k: &[usize]| checksum_cols(t.as_bytes(), false, k).unwrap().0;
        assert_eq!(c("a,1,x\n", &[1, 3]), c("a,2,x\n", &[1, 3]));
        assert_ne!(c("a,1,x\n", &[1, 3]), c("a,1,y\n", &[1, 3]));
    }
    #[test]
    fn percentiles() {
        let mut v: Vec<f64> = (1..=100).map(|x| x as f64).collect();
        assert!(summarize(&mut v).contains("p50=50 p90=90 p99=99"));
    }
    #[test]
    fn slo_parts() {
        assert!(status_ok("2xx", 204.0) && !status_ok("2xx", 503.0) && status_ok("200,201", 201.0));
        assert!((slo_target("99.9").unwrap() - 0.999).abs() < 1e-12);
    }
    #[test]
    fn json() {
        assert_eq!(json_num("{\"t_ms\":12.5,\"latency_ms\":3}", "latency_ms"), Some(3.0));
        assert_eq!(json_num("{\"t_ms\":12.5}", "t_ms"), Some(12.5));
    }
}
