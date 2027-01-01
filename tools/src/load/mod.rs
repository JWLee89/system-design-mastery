//! `sdm load http`: open-loop HTTP load generator (latency measured from the intended send time).
pub(crate) mod args;
mod client;
mod hist;
mod sched;

pub(crate) fn sched_rng(seed: u64) -> sched::Rng {
    sched::Rng(seed)
}

use args::Args;
use client::{Conn, ErrKind};
use hist::Hist;
use sched::{Profile, ReqSpec, Rng};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write;
use std::net::ToSocketAddrs;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const HELP: &str = "usage: sdm load http --url http://HOST:PORT[/path] [options]
  --rps R | --rps-profile \"0s:100,30s:500\"   --duration 10s   --warmup 0s (excluded from stats)
  --concurrency 256 (max in flight; excess scheduled requests count as dropped_client)
  --method GET  --path-file F | --trace F  --body-file F  --header \"K: V\" (repeatable)
  --timeout 2s  --keepalive on|off  --report json|text  --interval 1s  --out FILE (per-request JSON lines)
  --retry N (alias --retries)  --retry-backoff exp:BASE_MS:MAX_MS[:jitter] (e.g. exp:100:2000:jitter or exp:100ms)
  --retry-budget 0.1|10% (retries <= fraction of first attempts)  --retry-on 5xx,timeout,reset,connect,503 (default 5xx,timeout,reset)
  Report adds attempts, retries, retry_budget_exhausted; latency still spans intended send -> final outcome incl. backoff.
Open loop: requests are scheduled at the target rate regardless of responses; latency = completion - intended send.";

const TCP_HELP: &str = "usage: sdm load tcp --addr HOST:PORT --payload-file F [options]
  Raw TCP echo load: each request writes the payload file's bytes and waits for the same number of bytes back.
  --rps R | --rps-profile \"0s:100,30s:500\"   --duration 10s   --warmup 0s   --concurrency 256
  --timeout 2s  --keepalive on|off  --report json|text  --interval 1s  --out FILE
Open loop, same report as load http (a successful echo is counted as status 200).";

const TCP_FLAGS: &[&str] = &[
    "addr", "payload-file", "rps", "rps-profile", "duration", "concurrency", "timeout", "warmup", "keepalive", "report", "interval",
    "out", "seed",
];

const FLAGS: &[&str] = &[
    "url", "rps", "rps-profile", "duration", "concurrency", "method", "path-file", "trace", "body-file", "header", "timeout",
    "warmup", "keepalive", "report", "interval", "out", "seed", "retry", "retries", "retry-backoff", "retry-budget", "retry-on",
];

#[derive(Clone)]
struct Retry {
    max: u32,
    base: f64,
    cap: f64,
    jitter: bool,
    budget: f64,
    s5xx: bool,
    on: [bool; 4],
    codes: Vec<u16>,
}

fn ms_or_dur(s: &str) -> Result<f64, String> {
    match s.parse::<f64>() {
        Ok(v) => Ok(v),
        Err(_) => args::parse_duration(s).map(|d| d.as_secs_f64() * 1e3),
    }
}

fn parse_retry(a: &Args) -> Result<Retry, String> {
    let max = match (a.num::<u32>("retry")?, a.num::<u32>("retries")?) {
        (Some(n), _) | (None, Some(n)) => n,
        _ => 0,
    };
    let (mut base, mut cap, mut jitter) = (0.0, 0.0, false);
    if let Some(b) = a.get("retry-backoff") {
        let p: Vec<&str> = b.split(':').collect();
        if p[0] != "exp" || p.len() < 2 {
            return Err(format!("usage: --retry-backoff exp:BASE_MS:MAX_MS[:jitter], got '{b}'"));
        }
        base = ms_or_dur(p[1]).map_err(|e| format!("usage: --retry-backoff: {e}"))?;
        cap = match p.get(2) {
            Some(&"jitter") | None => base * 64.0,
            Some(c) => ms_or_dur(c).map_err(|e| format!("usage: --retry-backoff: {e}"))?,
        };
        jitter = p.contains(&"jitter");
    }
    let budget = match a.get("retry-budget") {
        None => f64::INFINITY,
        Some(s) => match s.strip_suffix('%') {
            Some(p) => p.parse::<f64>().map_err(|_| "usage: bad --retry-budget")? / 100.0,
            None => s.parse::<f64>().map_err(|_| "usage: bad --retry-budget")?,
        },
    };
    let (mut s5xx, mut on, mut codes) = (false, [false; 4], vec![]);
    for t in a.get("retry-on").unwrap_or("5xx,timeout,reset").split(',') {
        match t.trim() {
            "5xx" => s5xx = true,
            "timeout" => on[0] = true,
            "connect" => on[1] = true,
            "reset" => on[2] = true,
            "other" => on[3] = true,
            c => codes.push(c.parse().map_err(|_| format!("usage: bad --retry-on token '{c}'"))?),
        }
    }
    Ok(Retry { max, base, cap, jitter, budget, s5xx, on, codes })
}

impl Retry {
    fn wants(&self, r: &Result<u16, ErrKind>) -> bool {
        match r {
            Ok(c) => (self.s5xx && *c >= 500) || self.codes.contains(c),
            Err(e) => self.on[*e as usize],
        }
    }
    fn delay(&self, k: u32, rng: &mut Rng) -> Duration {
        let d = (self.base * 2f64.powi(k as i32)).min(self.cap);
        let d = if self.jitter { d * (rng.next_u64() % 10_000) as f64 / 10_000.0 } else { d };
        Duration::from_secs_f64(d / 1e3)
    }
}

pub fn run(argv: Vec<String>) -> Result<(), String> {
    match argv.first().map(|s| s.as_str()) {
        Some("http") => {}
        Some("-h" | "--help" | "help") => {
            println!("{HELP}");
            return Ok(());
        }
        Some("tcp") => {
            if argv.iter().any(|a| a == "--help" || a == "-h") {
                println!("{TCP_HELP}");
                return Ok(());
            }
            return http(&Args::parse(&argv[1..], TCP_FLAGS)?, true);
        }
        _ => {
            eprintln!("{HELP}");
            return Err("usage: sdm load http ...".into());
        }
    }
    if argv.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    http(&Args::parse(&argv[1..], FLAGS)?, false)
}

#[derive(Clone, Default)]
struct Iv {
    sent: u64,
    completed: u64,
    errors: u64,
    dropped: u64,
    hist: Hist,
}

#[derive(Default)]
struct Stats {
    iv: Vec<Iv>,
    status: BTreeMap<u16, u64>,
    errs: [u64; 4],
    hist: Hist,
    attempts: u64,
    retries: u64,
    budget_ex: u64,
}

impl Stats {
    fn at(&mut self, i: usize) -> &mut Iv {
        if self.iv.len() <= i {
            self.iv.resize(i + 1, Iv::default());
        }
        &mut self.iv[i]
    }
    fn merge(&mut self, o: Stats) {
        for (i, v) in o.iv.into_iter().enumerate() {
            let t = self.at(i);
            t.sent += v.sent;
            t.completed += v.completed;
            t.errors += v.errors;
            t.dropped += v.dropped;
            t.hist.merge(&v.hist);
        }
        for (k, v) in o.status {
            *self.status.entry(k).or_default() += v;
        }
        for i in 0..4 {
            self.errs[i] += o.errs[i];
        }
        self.hist.merge(&o.hist);
        self.attempts += o.attempts;
        self.retries += o.retries;
        self.budget_ex += o.budget_ex;
    }
}

struct Job {
    at: Duration, // intended send time since start
    spec: usize,
}

fn http(a: &Args, tcp: bool) -> Result<(), String> {
    let (hp, base_path) = if tcp {
        (a.get("addr").ok_or("usage: --addr is required")?, "/".to_string())
    } else {
        let url = a.get("url").ok_or("usage: --url is required")?;
        let rest = url.strip_prefix("http://").ok_or("usage: only http:// URLs are supported")?;
        match rest.find('/') {
            Some(i) => (&rest[..i], rest[i..].to_string()),
            None => (rest, "/".to_string()),
        }
    };
    let hostport = if hp.contains(':') { hp.to_string() } else { format!("{hp}:80") };
    let addr = hostport.to_socket_addrs().map_err(|e| format!("cannot resolve {hostport}: {e}"))?.next().ok_or("no address")?;
    let method = a.get("method").unwrap_or("GET").to_uppercase();
    let timeout = a.duration("timeout")?.unwrap_or(Duration::from_secs(2));
    let warmup = a.duration("warmup")?.unwrap_or(Duration::ZERO);
    let measure = a.duration("duration")?.unwrap_or(Duration::from_secs(10));
    let interval = a.duration("interval")?.unwrap_or(Duration::from_secs(1)).max(Duration::from_millis(10));
    let conc = a.num::<usize>("concurrency")?.unwrap_or(256).max(1);
    let keepalive = match a.get("keepalive").unwrap_or("on") {
        "on" => true,
        "off" => false,
        o => return Err(format!("usage: --keepalive on|off, got '{o}'")),
    };
    let json = match a.get("report").unwrap_or("text") {
        "json" => true,
        "text" => false,
        o => return Err(format!("usage: --report json|text, got '{o}'")),
    };
    let body = match a.get(if tcp { "payload-file" } else { "body-file" }) {
        Some(f) => Some(std::fs::read(f).map_err(|e| format!("{f}: {e}"))?),
        None => None,
    };
    let headers: Vec<String> = a.all("header").to_vec();
    let host_hdr = hp.to_string();

    // Request specs and arrival schedule.
    let trace = match a.get("trace") {
        Some(f) => Some(sched::read_trace(f)?),
        None => None,
    };
    let specs: Vec<ReqSpec> = if let Some(t) = &trace {
        t.iter().map(|x| x.1.clone()).collect()
    } else if let Some(f) = a.get("path-file") {
        sched::read_paths(f, &method)?
    } else {
        vec![ReqSpec { method: method.clone(), path: base_path, body_len: None, user: None }]
    };
    let profile = match (a.get("rps-profile"), a.count("rps")?) {
        (Some(p), _) => Profile::parse(p)?,
        (None, Some(r)) if r > 0.0 => Profile::constant(r),
        _ if trace.is_some() => Profile::constant(1.0),
        _ => return Err("usage: need --rps or --rps-profile (or --trace)".into()),
    };
    let total = warmup + measure;

    let out: Option<Arc<Mutex<std::io::BufWriter<std::fs::File>>>> = match a.get("out") {
        Some(f) => Some(Arc::new(Mutex::new(std::io::BufWriter::new(std::fs::File::create(f).map_err(|e| format!("{f}: {e}"))?)))),
        None => None,
    };

    let retry = Arc::new(parse_retry(a)?);
    let firsts = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let retried = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let seed0 = a.num::<u64>("seed")?.unwrap_or(42);
    let specs = Arc::new(specs);
    let inflight = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::channel::<Job>();
    let rx = Arc::new(Mutex::new(rx));
    let t0 = Instant::now();
    let ivl = interval.as_secs_f64();
    let mut handles = Vec::new();
    for wi in 0..conc {
        let (retry, firsts, retried) = (retry.clone(), firsts.clone(), retried.clone());
        let (rx, specs, inflight, out) = (rx.clone(), specs.clone(), inflight.clone(), out.clone());
        let (headers, host_hdr, body) = (headers.clone(), host_hdr.clone(), body.clone());
        handles.push(std::thread::spawn(move || {
            let mut st = Stats::default();
            let mut conn = Conn::new(addr, timeout);
            let mut req = Vec::with_capacity(512);
            let mut wrng = Rng(seed0 ^ (wi as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            loop {
                let job = { rx.lock().unwrap().recv() };
                let Ok(job) = job else { break };
                let sp = &specs[job.spec];
                req.clear();
                if tcp {
                    req.extend_from_slice(body.as_deref().unwrap_or(b"ping\n"));
                }
                let blen = sp.body_len.or(body.as_ref().map(|b| b.len()));
                if !tcp {
                    let _ = write!(req_w(&mut req), "{} {} HTTP/1.1\r\nHost: {}\r\n", sp.method, sp.path, host_hdr);
                }
                for h in headers.iter().filter(|_| !tcp) {
                    req.extend_from_slice(h.as_bytes());
                    req.extend_from_slice(b"\r\n");
                }
                if let Some(u) = sp.user.as_ref().filter(|_| !tcp) {
                    let _ = write!(req_w(&mut req), "X-User-Id: {u}\r\n");
                }
                if !keepalive && !tcp {
                    req.extend_from_slice(b"Connection: close\r\n");
                }
                if tcp {
                } else if let Some(n) = blen {
                    let _ = write!(req_w(&mut req), "Content-Length: {n}\r\n\r\n");
                    match (&body, sp.body_len) {
                        (Some(b), None) => req.extend_from_slice(b),
                        _ => req.resize(req.len() + n, b'x'),
                    }
                } else {
                    req.extend_from_slice(b"\r\n");
                }
                let once = |conn: &mut Conn| if tcp { conn.echo(&req, keepalive).map(|_| 200) } else { conn.http(&req, sp.method == "HEAD", keepalive) };
                firsts.fetch_add(1, SeqCst);
                let (mut r, mut tries, mut denied) = (once(&mut conn), 1u64, 0u64);
                while !tcp && (tries as u32) <= retry.max && retry.wants(&r) {
                    if (retried.load(SeqCst) + 1) as f64 > retry.budget * firsts.load(SeqCst) as f64 {
                        denied += 1;
                        break;
                    }
                    retried.fetch_add(1, SeqCst);
                    let d = retry.delay(tries as u32 - 1, &mut wrng);
                    if !d.is_zero() {
                        std::thread::sleep(d);
                    }
                    r = once(&mut conn);
                    tries += 1;
                }
                inflight.fetch_sub(1, SeqCst);
                let lat = t0.elapsed().saturating_sub(job.at);
                let measured = job.at >= warmup;
                if measured {
                    let i = ((job.at - warmup).as_secs_f64() / ivl) as usize;
                    st.attempts += tries;
                    st.retries += tries - 1;
                    st.budget_ex += denied;
                    let iv = st.at(i);
                    iv.completed += 1;
                    let us = lat.as_micros() as u64;
                    match &r {
                        Ok(c) => {
                            iv.hist.record(us);
                            st.hist.record(us);
                            *st.status.entry(*c).or_default() += 1;
                        }
                        Err(e) => {
                            iv.errors += 1;
                            st.errs[*e as usize] += 1;
                        }
                    }
                }
                if let Some(o) = &out {
                    let (code, err) = match &r {
                        Ok(c) => (*c, ""),
                        Err(ErrKind::Timeout) => (0, "timeout"),
                        Err(ErrKind::Connect) => (0, "connect"),
                        Err(ErrKind::Reset) => (0, "reset"),
                        Err(ErrKind::Other) => (0, "other"),
                    };
                    let _ = writeln!(
                        o.lock().unwrap(),
                        "{{\"t_ms\":{:.3},\"latency_ms\":{:.3},\"status\":{code},\"error\":\"{err}\",\"warmup\":{},\"attempts\":{tries}}}",
                        job.at.as_secs_f64() * 1e3,
                        lat.as_secs_f64() * 1e3,
                        !measured
                    );
                }
            }
            st
        }));
    }

    // Scheduler (this thread): compute intended send times, dispatch without waiting for responses.
    let mut sst = Stats::default();
    let mut rng = Rng(a.num::<u64>("seed")?.unwrap_or(42));
    let mut next = 0.0f64;
    let mut idx = 0usize;
    loop {
        let (at, spec) = match &trace {
            Some(t) => match t.get(idx) {
                Some((ts, _)) if a.get("duration").is_some() && *ts > total.as_secs_f64() => break,
                Some((ts, _)) => (*ts, idx),
                None => break,
            },
            None => {
                let at = next;
                next += 1.0 / profile.rate_at(at).max(1e-6);
                (at, if specs.len() == 1 { 0 } else { (rng.next_u64() % specs.len() as u64) as usize })
            }
        };
        idx += 1;
        if trace.is_none() && at >= total.as_secs_f64() {
            break;
        }
        let at_d = Duration::from_secs_f64(at);
        loop {
            let now = t0.elapsed();
            if now >= at_d {
                break;
            }
            let left = at_d - now;
            if left > Duration::from_micros(300) {
                std::thread::sleep(left - Duration::from_micros(200));
            } else {
                std::hint::spin_loop();
            }
        }
        let measured = at_d >= warmup;
        let i = if measured { ((at_d - warmup).as_secs_f64() / ivl) as usize } else { 0 };
        if inflight.load(SeqCst) >= conc {
            if measured {
                sst.at(i).dropped += 1;
            }
            continue;
        }
        if measured {
            sst.at(i).sent += 1;
        }
        inflight.fetch_add(1, SeqCst);
        let _ = tx.send(Job { at: at_d, spec });
    }
    drop(tx);
    for h in handles {
        sst.merge(h.join().map_err(|_| "worker panicked")?);
    }
    if let Some(o) = out {
        let _ = o.lock().unwrap().flush();
    }
    let elapsed = if trace.is_some() && a.get("duration").is_none() {
        trace.as_ref().map_or(0.0, |t| t.last().unwrap().0 - warmup.as_secs_f64()).max(1e-9)
    } else {
        measure.as_secs_f64()
    };
    print!("{}", report(&sst, elapsed, ivl, json, a.get("interval").is_some(), &profile.describe()));
    Ok(())
}

/// io::Write adapter over a Vec so `write!` works while keeping `req` borrowable.
fn req_w(v: &mut Vec<u8>) -> &mut Vec<u8> {
    v
}

fn ms(us: u64) -> f64 {
    us as f64 / 1000.0
}

fn report(s: &Stats, secs: f64, ivl: f64, json: bool, show_iv: bool, desc: &str) -> String {
    let sent: u64 = s.iv.iter().map(|v| v.sent).sum();
    let done: u64 = s.iv.iter().map(|v| v.completed).sum();
    let dropped: u64 = s.iv.iter().map(|v| v.dropped).sum();
    let ok: u64 = s.status.iter().filter(|(c, _)| (200..300).contains(*c)).map(|(_, n)| n).sum();
    let h = &s.hist;
    let q = |x: f64| ms(h.quantile(x));
    let mut o = String::new();
    if json {
        let st: Vec<String> = s.status.iter().map(|(c, n)| format!("\"{c}\":{n}")).collect();
        let _ = write!(
            o,
            "{{\"sent\":{sent},\"completed\":{done},\"ok_2xx\":{ok},\"status_counts\":{{{}}},\"errors\":{{\"timeout\":{},\"connect\":{},\"reset\":{},\"other\":{}}},\"dropped_client\":{dropped},\"attempts\":{},\"retries\":{},\"retry_budget_exhausted\":{},\"achieved_rps\":{:.2},\"latency_ms\":{{\"min\":{:.3},\"mean\":{:.3},\"p50\":{:.3},\"p90\":{:.3},\"p99\":{:.3},\"p999\":{:.3},\"max\":{:.3}}},\"intervals\":[",
            st.join(","), s.errs[0], s.errs[1], s.errs[2], s.errs[3], s.attempts, s.retries, s.budget_ex, done as f64 / secs,
            ms(h.min()), h.mean() / 1000.0, q(0.5), q(0.9), q(0.99), q(0.999), ms(h.max())
        );
        for (i, v) in s.iv.iter().enumerate() {
            let _ = write!(
                o,
                "{}{{\"t_s\":{:.3},\"sent\":{},\"completed\":{},\"errors\":{},\"dropped_client\":{},\"p50_ms\":{:.3},\"p99_ms\":{:.3}}}",
                if i > 0 { "," } else { "" }, i as f64 * ivl, v.sent, v.completed, v.errors, v.dropped,
                ms(v.hist.quantile(0.5)), ms(v.hist.quantile(0.99))
            );
        }
        o.push_str("]}\n");
    } else {
        let _ = writeln!(o, "load: {desc}");
        let _ = writeln!(o, "sent={sent} completed={done} ok_2xx={ok} dropped_client={dropped} achieved_rps={:.1}", done as f64 / secs);
        let _ = writeln!(o, "attempts={} retries={} retry_budget_exhausted={}", s.attempts, s.retries, s.budget_ex);
        let st: Vec<String> = s.status.iter().map(|(c, n)| format!("{c}:{n}")).collect();
        let _ = writeln!(o, "status: {}", st.join(" "));
        let _ = writeln!(o, "errors: timeout={} connect={} reset={} other={}", s.errs[0], s.errs[1], s.errs[2], s.errs[3]);
        let _ = writeln!(
            o,
            "latency_ms: min={:.3} mean={:.3} p50={:.3} p90={:.3} p99={:.3} p999={:.3} max={:.3}",
            ms(h.min()), h.mean() / 1000.0, q(0.5), q(0.9), q(0.99), q(0.999), ms(h.max())
        );
        if show_iv {
            let _ = writeln!(o, "t_s sent completed errors dropped p50_ms p99_ms");
            for (i, v) in s.iv.iter().enumerate() {
                let _ = writeln!(
                    o, "{:.1} {} {} {} {} {:.3} {:.3}",
                    i as f64 * ivl, v.sent, v.completed, v.errors, v.dropped, ms(v.hist.quantile(0.5)), ms(v.hist.quantile(0.99))
                );
            }
        }
    }
    o
}

#[cfg(test)]
mod tcp_tests {
    use std::io::{Read, Write};

    #[test]
    fn tcp_echo_load_runs() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut s = s;
                    let mut b = [0u8; 256];
                    while let Ok(n) = s.read(&mut b) {
                        if n == 0 || s.write_all(&b[..n]).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        let f = std::env::temp_dir().join("sdm_tcp_payload.txt");
        std::fs::write(&f, b"hello\n").unwrap();
        let argv: Vec<String> = ["tcp", "--addr", &addr.to_string(), "--payload-file", f.to_str().unwrap(), "--rps", "200", "--duration", "300ms", "--concurrency", "4", "--report", "json", "--out", "/dev/null"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        super::run(argv).unwrap();
    }
}
