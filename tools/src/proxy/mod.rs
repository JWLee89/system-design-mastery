//! `sdm proxy`: fault-injecting TCP proxy with a runtime admin API. See tools/CONTRACT.md.
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const HELP: &str = "usage: sdm proxy --listen :P --upstream HOST:PORT [--admin :AP] [fault flags]
  Forwards TCP bytes from --listen to --upstream. Faults can be given as flags (--latency_ms 50) or changed at runtime:
    POST /faults   JSON body with any subset of keys (merged), e.g. {\"latency_ms\":100,\"drop_rate\":0.1}
    GET /faults    current state;   DELETE /faults   clear all faults
  Faults (applied per forwarded chunk, in each direction, unless noted):
    latency_ms        delay before forwarding each chunk (one-way, per chunk: request+response adds >=2x)
    jitter_ms         plus uniform random 0..jitter_ms
    drop_rate         0-1 probability per chunk that the connection is closed mid-stream
    blackhole         new connections are accepted, never forwarded, data discarded
    refuse            new connections are closed immediately
    bandwidth_kbps    throttle to this many kilobits/s per direction (0 = unlimited)
    corrupt_rate      0-1 probability per chunk that one byte is flipped
    after_bytes_close close a connection after N bytes total (both directions; 0 = off)
    partition         true: new AND existing connections silently stop forwarding (data discarded)
  --fault-schedule \"0s:healthy,30s:latency_ms=200;drop_rate=0.1,60s:healthy\"|FILE   timed fault changes (as POST /faults);
    `healthy` = back to the startup faults, else key=value pairs joined by ';' applied on top of them
  Admin port defaults to none (no admin API) if --admin is omitted.";

#[derive(Clone, Default, Debug)]
struct Faults {
    latency_ms: f64,
    jitter_ms: f64,
    drop_rate: f64,
    blackhole: bool,
    refuse: bool,
    bandwidth_kbps: f64,
    corrupt_rate: f64,
    after_bytes_close: u64,
    partition: bool,
}

impl Faults {
    fn set(&mut self, k: &str, v: &str) -> Result<(), String> {
        let b = || matches!(v, "true" | "1" | "on");
        let n = || v.parse::<f64>().map_err(|_| format!("bad number for {k}: {v}"));
        match k {
            "latency_ms" => self.latency_ms = n()?,
            "jitter_ms" => self.jitter_ms = n()?,
            "drop_rate" => self.drop_rate = n()?,
            "blackhole" => self.blackhole = b(),
            "refuse" => self.refuse = b(),
            "bandwidth_kbps" => self.bandwidth_kbps = n()?,
            "corrupt_rate" => self.corrupt_rate = n()?,
            "after_bytes_close" => self.after_bytes_close = n()? as u64,
            "partition" => self.partition = b(),
            _ => return Err(format!("unknown fault '{k}'")),
        }
        Ok(())
    }
    fn json(&self) -> String {
        format!(
            "{{\"latency_ms\":{},\"jitter_ms\":{},\"drop_rate\":{},\"blackhole\":{},\"refuse\":{},\"bandwidth_kbps\":{},\"corrupt_rate\":{},\"after_bytes_close\":{},\"partition\":{}}}",
            self.latency_ms, self.jitter_ms, self.drop_rate, self.blackhole, self.refuse, self.bandwidth_kbps,
            self.corrupt_rate, self.after_bytes_close, self.partition
        )
    }
}

/// Parse a flat JSON object of scalars into (key, raw value) pairs.
fn parse_flat_json(s: &str) -> Result<Vec<(String, String)>, String> {
    let t = s.trim();
    let inner = t.strip_prefix('{').and_then(|x| x.strip_suffix('}')).ok_or("body must be a JSON object")?;
    let mut out = Vec::new();
    for part in inner.split(',').filter(|p| !p.trim().is_empty()) {
        let (k, v) = part.split_once(':').ok_or("bad JSON pair")?;
        out.push((k.trim().trim_matches('"').to_string(), v.trim().trim_matches('"').to_string()));
    }
    Ok(out)
}

struct Shared {
    faults: Mutex<Faults>,
    ctr: AtomicU64,
}

impl Shared {
    fn get(&self) -> Faults {
        self.faults.lock().unwrap().clone()
    }
    fn rand(&self) -> f64 {
        let mut x = self.ctr.fetch_add(0x9e3779b97f4a7c15, Ordering::Relaxed);
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        let x = x ^ (x >> 31);
        (x >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn addr(s: &str) -> String {
    if s.starts_with(':') { format!("0.0.0.0{s}") } else { s.to_string() }
}

pub fn run(args: Vec<String>) -> Result<(), String> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let (mut listen, mut upstream, mut admin) = (None, None, None);
    let mut schedule = None;
    let mut f = Faults::default();
    let mut i = 0;
    while i < args.len() {
        let k = args[i].strip_prefix("--").ok_or_else(|| format!("usage: unexpected argument '{}'", args[i]))?;
        let (k, inline) = match k.split_once('=') {
            Some((a, b)) => (a.to_string(), Some(b.to_string())),
            None => (k.to_string(), None),
        };
        let bool_flag = matches!(k.as_str(), "blackhole" | "refuse" | "partition");
        let v = match inline {
            Some(v) => v,
            None if bool_flag && args.get(i + 1).is_none_or(|n| n.starts_with("--")) => "true".into(),
            None => {
                i += 1;
                args.get(i).cloned().ok_or_else(|| format!("usage: --{k} needs a value"))?
            }
        };
        i += 1;
        match k.as_str() {
            "listen" => listen = Some(v),
            "upstream" => upstream = Some(v),
            "admin" => admin = Some(v),
            "fault-schedule" => schedule = Some(super::backend::parse_schedule(&v)?),
            _ => f.set(&k, &v).map_err(|e| format!("usage: {e}"))?,
        }
    }
    let listen = addr(&listen.ok_or("usage: --listen is required")?);
    let upstream = upstream.ok_or("usage: --upstream is required")?;
    let base = f.clone();
    let sh = Arc::new(Shared { faults: Mutex::new(f), ctr: AtomicU64::new(0x5eed) });
    if let Some(a) = admin {
        let l = TcpListener::bind(addr(&a)).map_err(|e| format!("admin bind {a}: {e}"))?;
        let sh = sh.clone();
        thread::spawn(move || {
            for s in l.incoming().flatten() {
                let sh = sh.clone();
                thread::spawn(move || admin_conn(s, &sh));
            }
        });
    }
    if let Some(sc) = schedule {
        let sh = sh.clone();
        let t0 = std::time::Instant::now();
        thread::spawn(move || {
            for (at, kv) in sc {
                if let Some(w) = Duration::from_millis(at).checked_sub(t0.elapsed()) {
                    thread::sleep(w);
                }
                let mut n = base.clone();
                match kv.iter().try_for_each(|(k, v)| n.set(k, v)) {
                    Ok(()) => {
                        *sh.faults.lock().unwrap() = n;
                        eprintln!("fault-schedule: t={at}ms {kv:?}");
                    }
                    Err(e) => eprintln!("fault-schedule: t={at}ms: {e}"),
                }
            }
        });
    }
    let l = TcpListener::bind(&listen).map_err(|e| format!("bind {listen}: {e}"))?;
    eprintln!("sdm proxy: {listen} -> {upstream}");
    for c in l.incoming().flatten() {
        let (sh, up) = (sh.clone(), upstream.clone());
        thread::spawn(move || conn(c, &up, sh));
    }
    Ok(())
}

fn admin_conn(mut s: TcpStream, sh: &Shared) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let (head_end, clen) = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
            let cl = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0usize);
            break (p + 4, cl);
        }
        match s.read(&mut tmp) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    };
    while buf.len() < head_end + clen {
        match s.read(&mut tmp) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let body = String::from_utf8_lossy(&buf[head_end..head_end + clen]).to_string();
    let mut rl = head.lines().next().unwrap_or("").split_whitespace();
    let (method, path) = (rl.next().unwrap_or(""), rl.next().unwrap_or(""));
    let (code, out) = if path.split('?').next() != Some("/faults") {
        (404, "{\"error\":\"not found\"}".to_string())
    } else {
        match method {
            "GET" => (200, sh.get().json()),
            "DELETE" => {
                *sh.faults.lock().unwrap() = Faults::default();
                (200, sh.get().json())
            }
            "POST" | "PUT" => {
                let r = parse_flat_json(&body).and_then(|kv| {
                    let mut g = sh.faults.lock().unwrap();
                    let mut n = g.clone();
                    for (k, v) in kv {
                        n.set(&k, &v)?;
                    }
                    *g = n;
                    Ok(g.json())
                });
                match r {
                    Ok(j) => (200, j),
                    Err(e) => (400, format!("{{\"error\":\"{e}\"}}")),
                }
            }
            _ => (405, "{\"error\":\"method not allowed\"}".into()),
        }
    };
    let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
}

fn conn(c: TcpStream, upstream: &str, sh: Arc<Shared>) {
    let f = sh.get();
    if f.refuse {
        return;
    }
    let _ = c.set_nodelay(true);
    if f.blackhole {
        let mut c = c;
        let mut b = [0u8; 4096];
        while matches!(c.read(&mut b), Ok(n) if n > 0) {}
        return;
    }
    let Ok(u) = TcpStream::connect(upstream) else { return };
    let _ = u.set_nodelay(true);
    let total = Arc::new(AtomicU64::new(0));
    let (c2, u2) = (c.try_clone().unwrap(), u.try_clone().unwrap());
    let (sh2, t2) = (sh.clone(), total.clone());
    let h = thread::spawn(move || pump(c2, u2, sh2, t2));
    pump(u, c, sh, total);
    let _ = h.join();
}

fn pump(mut from: TcpStream, mut to: TcpStream, sh: Arc<Shared>, total: Arc<AtomicU64>) {
    let mut buf = vec![0u8; 16384];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let f = sh.get();
        if f.partition {
            continue;
        }
        if f.drop_rate > 0.0 && sh.rand() < f.drop_rate {
            break;
        }
        let d = f.latency_ms + if f.jitter_ms > 0.0 { sh.rand() * f.jitter_ms } else { 0.0 };
        if d > 0.0 {
            thread::sleep(Duration::from_secs_f64(d / 1000.0));
        }
        if f.bandwidth_kbps > 0.0 {
            thread::sleep(Duration::from_secs_f64(n as f64 * 8.0 / (f.bandwidth_kbps * 1000.0)));
        }
        if f.corrupt_rate > 0.0 && sh.rand() < f.corrupt_rate {
            let p = (sh.rand() * n as f64) as usize % n;
            buf[p] ^= 0xff;
        }
        let mut send = n;
        let mut close = false;
        if f.after_bytes_close > 0 {
            let before = total.fetch_add(n as u64, Ordering::SeqCst);
            if before + n as u64 >= f.after_bytes_close {
                send = f.after_bytes_close.saturating_sub(before) as usize;
                close = true;
            }
        }
        if to.write_all(&buf[..send]).is_err() || close {
            break;
        }
    }
    let _ = to.shutdown(Shutdown::Both);
    let _ = from.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn json_and_faults() {
        let mut f = Faults::default();
        for (k, v) in parse_flat_json("{\"latency_ms\": 50, \"partition\": true}").unwrap() {
            f.set(&k, &v).unwrap();
        }
        assert_eq!(f.latency_ms, 50.0);
        assert!(f.partition);
        assert!(f.set("nope", "1").is_err());
    }
}
