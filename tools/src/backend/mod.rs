//! `sdm backend`: configurable toy HTTP/1.1 server for LB, retry, overload and failure labs.
use crate::load::args::Args;
use crate::load::sched_rng;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const HELP: &str = "usage: sdm backend --port P [--name NAME] [--latency-ms 0] [--latency-dist const|exp|lognormal|bimodal]
  [--p99-factor 5] [--error-rate 0] [--max-concurrent 0 (=unlimited)] [--queue-len 128] [--cpu-ms 0] [--fail-mode none]
  [--fault-schedule \"0s:healthy,30s:error_rate=0.5;latency_ms=200,60s:healthy\"|FILE]  timed config changes (same as POST /__admin/config);
    `healthy` = back to startup config; else key=value pairs joined by ';' applied on top of the startup config
Endpoints: GET / | GET /work?ms=N | GET /health | POST /__admin/config (JSON) | GET /__admin/stats
Runtime config keys: latency_ms{dist,mean,p99_factor} error_rate max_concurrent queue_len cpu_ms fail_mode healthy";

#[derive(Clone)]
struct Cfg {
    dist: String,
    mean: f64,
    p99: f64,
    error_rate: f64,
    max_conc: usize,
    queue_len: usize,
    cpu_ms: f64,
    fail_mode: String,
    healthy: bool,
    since: Instant,
}

#[derive(Default)]
struct Gate {
    active: usize,
    queued: usize,
}

struct State {
    name: String,
    cfg: Mutex<Cfg>,
    gate: Mutex<Gate>,
    cv: Condvar,
    served: AtomicU64,
    rejected: AtomicU64,
    in_flight: AtomicUsize,
    samples: Mutex<Vec<f64>>,
    seed: AtomicU64,
}

#[derive(Debug, Clone, PartialEq)]
enum J {
    Num(f64),
    Str(String),
    Bool(bool),
    Null,
    Obj(BTreeMap<String, J>),
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn val(&mut self) -> Result<J, String> {
        self.ws();
        match self.s.get(self.i).copied() {
            Some(b'{') => {
                self.i += 1;
                let mut m = BTreeMap::new();
                loop {
                    self.ws();
                    if self.s.get(self.i) == Some(&b'}') {
                        self.i += 1;
                        return Ok(J::Obj(m));
                    }
                    let J::Str(k) = self.val()? else { return Err("object key must be a string".into()) };
                    self.ws();
                    if self.s.get(self.i) != Some(&b':') {
                        return Err("expected ':'".into());
                    }
                    self.i += 1;
                    m.insert(k, self.val()?);
                    self.ws();
                    if self.s.get(self.i) == Some(&b',') {
                        self.i += 1;
                    }
                }
            }
            Some(b'"') => {
                self.i += 1;
                let st = self.i;
                while self.i < self.s.len() && self.s[self.i] != b'"' {
                    self.i += 1;
                }
                let r = String::from_utf8_lossy(&self.s[st..self.i]).into_owned();
                self.i += 1;
                Ok(J::Str(r))
            }
            Some(_) => {
                let st = self.i;
                while self.i < self.s.len() && !matches!(self.s[self.i], b',' | b'}' | b' ' | b'\n' | b'\r' | b'\t') {
                    self.i += 1;
                }
                match std::str::from_utf8(&self.s[st..self.i]).unwrap_or("") {
                    "true" => Ok(J::Bool(true)),
                    "false" => Ok(J::Bool(false)),
                    "null" => Ok(J::Null),
                    n => n.parse().map(J::Num).map_err(|_| format!("bad JSON value '{n}'")),
                }
            }
            None => Err("unexpected end of JSON".into()),
        }
    }
}

impl Cfg {
    fn apply(&mut self, j: &J) -> Result<(), String> {
        let J::Obj(m) = j else { return Err("config must be a JSON object".into()) };
        for (k, v) in m {
            match (k.as_str(), v) {
                ("latency_ms", J::Num(n)) => self.mean = *n,
                ("latency_ms", J::Obj(o)) => {
                    for (k2, v2) in o {
                        match (k2.as_str(), v2) {
                            ("dist", J::Str(s)) if matches!(s.as_str(), "const" | "exp" | "lognormal" | "bimodal") => self.dist = s.clone(),
                            ("mean", J::Num(n)) => self.mean = *n,
                            ("p99_factor", J::Num(n)) => self.p99 = *n,
                            _ => return Err(format!("bad latency_ms.{k2}")),
                        }
                    }
                }
                ("error_rate", J::Num(n)) if (0.0..=1.0).contains(n) => self.error_rate = *n,
                ("max_concurrent", J::Num(n)) => self.max_conc = *n as usize,
                ("queue_len", J::Num(n)) => self.queue_len = *n as usize,
                ("cpu_ms", J::Num(n)) => self.cpu_ms = *n,
                ("fail_mode", J::Str(s)) => {
                    let ok = matches!(s.as_str(), "none" | "hang" | "reset" | "slow_start")
                        || s.strip_prefix("crash_after:").is_some_and(|n| n.parse::<u64>().is_ok());
                    if !ok {
                        return Err(format!("bad fail_mode '{s}'"));
                    }
                    self.fail_mode = s.clone();
                    self.since = Instant::now();
                }
                ("healthy", J::Bool(b)) => self.healthy = *b,
                _ => return Err(format!("bad config key or value: {k}")),
            }
        }
        Ok(())
    }
    fn json(&self) -> String {
        format!(
            "{{\"latency_ms\":{{\"dist\":\"{}\",\"mean\":{},\"p99_factor\":{}}},\"error_rate\":{},\"max_concurrent\":{},\"queue_len\":{},\"cpu_ms\":{},\"fail_mode\":\"{}\",\"healthy\":{}}}",
            self.dist, self.mean, self.p99, self.error_rate, self.max_conc, self.queue_len, self.cpu_ms, self.fail_mode, self.healthy
        )
    }
}

pub fn run(argv: Vec<String>) -> Result<(), String> {
    if argv.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let a = Args::parse(
        &argv,
        &["port", "name", "latency-ms", "latency-dist", "p99-factor", "error-rate", "max-concurrent", "queue-len", "cpu-ms", "fail-mode", "config", "fault-schedule"],
    )?;
    let port: u16 = a.num("port")?.ok_or("usage: --port is required")?;
    let name = a.get("name").map(String::from).unwrap_or_else(|| format!("backend-{port}"));
    let mut cfg = Cfg {
        dist: a.get("latency-dist").unwrap_or("const").into(),
        mean: a.num("latency-ms")?.unwrap_or(0.0),
        p99: a.num("p99-factor")?.unwrap_or(5.0),
        error_rate: a.num("error-rate")?.unwrap_or(0.0),
        max_conc: a.num("max-concurrent")?.unwrap_or(0),
        queue_len: a.num("queue-len")?.unwrap_or(128),
        cpu_ms: a.num("cpu-ms")?.unwrap_or(0.0),
        fail_mode: "none".into(),
        healthy: true,
        since: Instant::now(),
    };
    if let Some(m) = a.get("fail-mode") {
        cfg.apply(&J::Obj(BTreeMap::from([("fail_mode".to_string(), J::Str(m.into()))]))).map_err(|e| format!("usage: {e}"))?;
    }
    if let Some(c) = a.get("config") {
        let j = P { s: c.as_bytes(), i: 0 }.val().map_err(|e| format!("usage: --config: {e}"))?;
        cfg.apply(&j).map_err(|e| format!("usage: {e}"))?;
    }
    let sched = match a.get("fault-schedule") {
        Some(x) => Some(parse_schedule(x)?),
        None => None,
    };
    let base = cfg.clone();
    let l = TcpListener::bind(("0.0.0.0", port)).map_err(|e| format!("bind :{port}: {e}"))?;
    eprintln!("backend {name} listening on :{port}");
    let st = Arc::new(State {
        name,
        cfg: Mutex::new(cfg),
        gate: Mutex::new(Gate::default()),
        cv: Condvar::new(),
        served: 0.into(),
        rejected: 0.into(),
        in_flight: 0.into(),
        samples: Mutex::new(Vec::new()),
        seed: 1.into(),
    });
    if let Some(sc) = sched {
        let st = st.clone();
        let t0 = Instant::now();
        std::thread::spawn(move || {
            for (at, kv) in sc {
                if let Some(w) = Duration::from_millis(at).checked_sub(t0.elapsed()) {
                    std::thread::sleep(w);
                }
                let mut next = base.clone();
                next.since = Instant::now();
                let j = J::Obj(kv.iter().map(|(k, v)| (k.clone(), match v.as_str() {
                    "true" => J::Bool(true),
                    "false" => J::Bool(false),
                    x => x.parse().map(J::Num).unwrap_or_else(|_| J::Str(x.into())),
                })).collect());
                match next.apply(&j) {
                    Ok(()) => {
                        *st.cfg.lock().unwrap() = next;
                        st.cv.notify_all();
                        eprintln!("fault-schedule: t={at}ms {kv:?}");
                    }
                    Err(e) => eprintln!("fault-schedule: t={at}ms: {e}"),
                }
            }
        });
    }
    for c in l.incoming() {
        let Ok(c) = c else { continue };
        let st = st.clone();
        std::thread::spawn(move || conn(c, st));
    }
    Ok(())
}

/// `"0s:healthy,30s:error_rate=0.5;latency_ms=200"` (or a file of such entries, one per line or comma separated)
/// -> [(at_ms, key/value overrides; empty = back to baseline)], sorted by time. Shared with `sdm proxy`.
pub(crate) fn parse_schedule(s: &str) -> Result<Vec<(u64, Vec<(String, String)>)>, String> {
    let txt = std::fs::read_to_string(s).unwrap_or_else(|_| s.to_string());
    let mut v = Vec::new();
    for e in txt.split(|c| c == ',' || c == '\n').map(str::trim).filter(|e| !e.is_empty() && !e.starts_with('#')) {
        let (t, spec) = e.split_once(':').ok_or_else(|| format!("usage: --fault-schedule entry '{e}' needs TIME:SPEC"))?;
        let at = crate::generate::parse_duration_ms(t.trim()).map_err(|m| format!("usage: --fault-schedule: {m}"))?;
        let mut kv = Vec::new();
        if spec.trim() != "healthy" {
            for p in spec.split(';').map(str::trim).filter(|p| !p.is_empty()) {
                let (k, val) = p.split_once('=').ok_or_else(|| format!("usage: --fault-schedule: '{p}' needs key=value"))?;
                kv.push((k.trim().to_string(), val.trim().to_string()));
            }
        }
        v.push((at, kv));
    }
    v.sort_by_key(|x| x.0);
    Ok(v)
}

fn respond(w: &mut TcpStream, st: &State, code: u16, body: &str, close: bool) -> std::io::Result<()> {
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Service Unavailable",
    };
    write!(
        w,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Backend: {}\r\n{}\r\n{body}",
        body.len(), st.name, if close { "Connection: close\r\n" } else { "" }
    )
}

fn pct(v: &mut [f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((q * v.len() as f64).ceil() as usize).clamp(1, v.len()) - 1]
}

fn conn(s: TcpStream, st: Arc<State>) {
    let _ = s.set_nodelay(true);
    let mut w = match s.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let mut r = BufReader::new(s);
    let mut rng = sched_rng(st.seed.fetch_add(1, SeqCst) ^ Instant::now().elapsed().as_nanos() as u64 ^ 0xABCD);
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut it = line.split_whitespace();
        let (method, target) = (it.next().unwrap_or("").to_string(), it.next().unwrap_or("/").to_string());
        let (mut clen, mut close) = (0usize, false);
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).unwrap_or(0) == 0 {
                return;
            }
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
                if k == "content-length" {
                    clen = v.parse().unwrap_or(0);
                } else if k == "connection" && v.eq_ignore_ascii_case("close") {
                    close = true;
                }
            }
        }
        let mut body = vec![0u8; clen.min(1 << 20)];
        if r.read_exact(&mut body).is_err() {
            return;
        }
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let cfg = st.cfg.lock().unwrap().clone();
        let res = match (method.as_str(), path) {
            ("POST", "/__admin/config") => {
                let txt = String::from_utf8_lossy(&body).into_owned();
                let mut g = st.cfg.lock().unwrap();
                let mut next = g.clone();
                match (P { s: txt.as_bytes(), i: 0 }).val().and_then(|j| next.apply(&j)) {
                    Ok(()) => {
                        *g = next;
                        let b = g.json();
                        drop(g);
                        st.cv.notify_all();
                        respond(&mut w, &st, 200, &b, close)
                    }
                    Err(e) => respond(&mut w, &st, 400, &format!("{{\"error\":\"{e}\"}}"), close),
                }
            }
            (_, "/__admin/config") => respond(&mut w, &st, 200, &cfg.json(), close),
            (_, "/__admin/stats") => {
                let mut v = st.samples.lock().unwrap().clone();
                let g = st.gate.lock().unwrap();
                let b = format!(
                    "{{\"name\":\"{}\",\"served\":{},\"in_flight\":{},\"queue_depth\":{},\"rejected\":{},\"p50_ms\":{:.3},\"p99_ms\":{:.3}}}",
                    st.name, st.served.load(SeqCst), st.in_flight.load(SeqCst), g.queued, st.rejected.load(SeqCst), pct(&mut v, 0.5), pct(&mut v, 0.99)
                );
                drop(g);
                respond(&mut w, &st, 200, &b, close)
            }
            (_, "/health") => {
                if cfg.healthy {
                    respond(&mut w, &st, 200, "{\"status\":\"ok\"}", close)
                } else {
                    respond(&mut w, &st, 503, "{\"status\":\"unhealthy\"}", close)
                }
            }
            (_, "/" | "/work") => {
                match cfg.fail_mode.as_str() {
                    "hang" => loop {
                        std::thread::sleep(Duration::from_secs(3600));
                    },
                    "reset" => return,
                    _ => {}
                }
                // admission control
                let mut admitted = true;
                if cfg.max_conc > 0 {
                    let mut g = st.gate.lock().unwrap();
                    if g.active >= cfg.max_conc {
                        if g.queued >= cfg.queue_len {
                            admitted = false;
                        } else {
                            g.queued += 1;
                            while g.active >= st.cfg.lock().unwrap().max_conc.max(1) {
                                g = st.cv.wait(g).unwrap();
                            }
                            g.queued -= 1;
                            g.active += 1;
                        }
                    } else {
                        g.active += 1;
                    }
                }
                if !admitted {
                    st.rejected.fetch_add(1, SeqCst);
                    respond(&mut w, &st, 503, "{\"error\":\"overloaded\"}", close)
                } else {
                    st.in_flight.fetch_add(1, SeqCst);
                    let t = Instant::now();
                    let mean = query.split('&').find_map(|p| p.strip_prefix("ms=")).and_then(|v| v.parse::<f64>().ok());
                    let mut ms = match mean {
                        Some(m) => m,
                        None => match cfg.dist.as_str() {
                            "exp" => -cfg.mean * rng.f64().ln(),
                            "lognormal" => {
                                // sigma chosen so that p99 = mean * p99_factor (median = mean)
                                let sigma = (cfg.p99.max(1.0).ln() / 2.326).max(1e-6);
                                let n = (-2.0 * rng.f64().ln()).sqrt() * (std::f64::consts::TAU * rng.f64()).cos();
                                cfg.mean * (sigma * n).exp()
                            }
                            "bimodal" => if rng.f64() < 0.01 { cfg.mean * cfg.p99 } else { cfg.mean },
                            _ => cfg.mean,
                        },
                    };
                    if cfg.fail_mode == "slow_start" && cfg.since.elapsed() < Duration::from_secs(10) {
                        ms = ms * 5.0 + 50.0;
                    }
                    if ms > 0.0 {
                        std::thread::sleep(Duration::from_secs_f64(ms / 1000.0));
                    }
                    if cfg.cpu_ms > 0.0 {
                        let e = Instant::now();
                        while e.elapsed().as_secs_f64() * 1000.0 < cfg.cpu_ms {
                            std::hint::spin_loop();
                        }
                    }
                    let dur = t.elapsed().as_secs_f64() * 1000.0;
                    {
                        let mut v = st.samples.lock().unwrap();
                        if v.len() >= 4096 {
                            v.remove(0);
                        }
                        v.push(dur);
                    }
                    st.in_flight.fetch_sub(1, SeqCst);
                    if cfg.max_conc > 0 {
                        st.gate.lock().unwrap().active -= 1;
                        st.cv.notify_one();
                    }
                    let n = st.served.fetch_add(1, SeqCst) + 1;
                    let r = if rng.f64() < cfg.error_rate {
                        respond(&mut w, &st, 500, "{\"error\":\"injected\"}", close)
                    } else {
                        let b = format!(
                            "{{\"name\":\"{}\",\"pid\":{},\"in_flight\":{},\"served\":{n}}}",
                            st.name, std::process::id(), st.in_flight.load(SeqCst)
                        );
                        respond(&mut w, &st, 200, &b, close)
                    };
                    if let Some(k) = cfg.fail_mode.strip_prefix("crash_after:").and_then(|k| k.parse::<u64>().ok()) {
                        if n >= k {
                            let _ = w.flush();
                            std::process::exit(1);
                        }
                    }
                    r
                }
            }
            _ => respond(&mut w, &st, 404, "{\"error\":\"not found\"}", close),
        };
        if res.is_err() || close {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedule_parse() {
        let v = parse_schedule("0s:healthy,30s:error_rate=0.5;cpu_ms=2,1m:healthy").unwrap();
        assert_eq!((v[1].0, v[1].1.len(), v[2].0), (30_000, 2, 60_000));
        assert!(v[0].1.is_empty() && parse_schedule("bad").is_err());
    }
    #[test]
    fn config_json() {
        let j = P { s: br#"{"latency_ms":{"dist":"exp","mean":20},"error_rate":0.5,"healthy":false}"#, i: 0 }.val().unwrap();
        let mut c = Cfg { dist: "const".into(), mean: 0.0, p99: 5.0, error_rate: 0.0, max_conc: 0, queue_len: 1, cpu_ms: 0.0, fail_mode: "none".into(), healthy: true, since: Instant::now() };
        c.apply(&j).unwrap();
        assert_eq!((c.dist.as_str(), c.mean, c.error_rate, c.healthy), ("exp", 20.0, 0.5, false));
        assert!(c.apply(&P { s: b"{\"bogus\":1}", i: 0 }.val().unwrap()).is_err());
    }
}
