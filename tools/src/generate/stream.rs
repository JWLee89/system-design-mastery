//! Time-ordered / trace generators: events, keys, urls, metrics, messages, graph, trace.
use super::args::Args;
use super::data::*;
use super::open;
use super::rng::{Dist, Rng, Scramble, cumulative, mix64};
use super::sink::Sink;
use std::fmt::Write as _;
use std::io::Write;

type W = Option<Box<dyn Write>>;
const B62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn dist(a: &Args, key: &str, default: &str, n: u64, extra: bool) -> Result<Dist, String> {
    Dist::parse(a.str(key).unwrap_or(default), n, extra)
}

fn rate(a: &Args, default: f64) -> Result<f64, String> {
    let r = a.f64("rate-per-sec", default)?;
    if r <= 0.0 { Err("usage: --rate-per-sec must be > 0".into()) } else { Ok(r) }
}

/// "k=v,k=v" -> lookup.
fn kv<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    s.split(',').filter_map(|p| p.split_once('=')).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim())
}

struct Burst {
    at: f64,
    len: f64,
    x: f64,
}

fn parse_burst(s: &str) -> Result<Burst, String> {
    let d = |k: &str| -> Result<f64, String> {
        super::args::parse_duration_ms(kv(s, k).ok_or(format!("usage: --burst needs {k}=..."))?).map(|v| v as f64)
    };
    let x = kv(s, "x").ok_or("usage: --burst needs x=...")?.parse::<f64>().map_err(|_| "usage: --burst x not a number")?;
    Ok(Burst { at: d("at")?, len: d("len")?, x })
}

fn base62(mut v: u64, out: &mut [u8; 7]) {
    for i in (0..7).rev() {
        out[i] = B62[(v % 62) as usize];
        v /= 62;
    }
}

pub fn events(a: &Args, w: W) -> Result<(), String> {
    let base_rate = rate(a, 100.0)?;
    let users = a.count("users", 100_000)?.max(1);
    let start = a.time("start", "2026-01-01")? * 1000;
    let burst = a.str("burst").map(parse_burst).transpose()?;
    let uskew = dist(a, "user-skew", "zipf:1.1", users, false)?;
    let cskew = Dist::parse("zipf:1.1", COUNTRIES.len() as u64, false)?;
    let (mut s, c) = open(a, &["ts", "user_id", "session_id", "event_type", "page", "device", "country", "latency_ms"], "events", 1000, w)?;
    let sc = Scramble::new(users, c.seed);
    let mut r = Rng::keyed(c.seed, 20, c.start_id);
    const EV: [&str; 5] = ["view", "click", "search", "add_to_cart", "purchase"];
    let ev = cumulative(&[70, 18, 6, 4, 2]);
    const DEV: [&str; 3] = ["mobile", "desktop", "tablet"];
    let dv = cumulative(&[55, 40, 5]);
    let mut off = 0.0f64;
    let mut t = String::new();
    for _ in 0..c.count {
        let mult = burst.as_ref().map_or(1.0, |b| if off >= b.at && off < b.at + b.len { b.x } else { 1.0 });
        off += r.exp(base_rate * mult) * 1000.0;
        let ts = start + off as i64;
        let uid = 1 + sc.permute(uskew.sample(&mut r) - 1);
        // session: a user's activity within the same 30-minute window
        let sess = mix64(uid.wrapping_mul(0x9E37_79B9) ^ (ts / 1_800_000) as u64 ^ c.seed) & 0xFFFF_FFFF_FFFF;
        let et = r.weighted(&ev);
        t.clear();
        match et {
            2 => {
                let _ = write!(t, "/search?q={}", SEARCH_TERMS[r.below(SEARCH_TERMS.len() as u64) as usize]);
            }
            3 | 4 => t.push_str(if et == 3 { "/cart" } else { "/checkout" }),
            _ => {
                if r.chance(0.15) {
                    t.push('/');
                } else {
                    let _ = write!(t, "/products/{}", 1 + r.below(10_000));
                }
            }
        }
        let dev = DEV[r.weighted(&dv)];
        let ctry = COUNTRIES[(cskew.sample(&mut r) - 1) as usize];
        let lat = (r.lognormal(120.0, 0.7) as i64).max(1);
        s.row_start();
        s.ts_ms(ts);
        s.uint(uid);
        t.insert_str(0, "");
        let mut sid = String::with_capacity(12);
        let _ = write!(sid, "{sess:012x}");
        s.str(&sid);
        s.str(EV[et]);
        s.str(&t);
        s.str(dev);
        s.str(ctry);
        s.int(lat);
        s.row_end();
        if s.failed() {
            break;
        }
    }
    s.finish().map(|_| ())
}

pub fn keys(a: &Args, w: W) -> Result<(), String> {
    let ks = a.count("keyspace", 1_000_000)?.max(1);
    let spec = a.str("dist").unwrap_or("zipf:0.99");
    let d = Dist::parse(spec, ks, true)?;
    let latest = spec.starts_with("latest");
    let rr = a.f64("read-ratio", 0.95)?;
    let rps = rate(a, 1000.0)?;
    let (mut s, c) = open(a, &["ts_offset_ms", "op", "key"], "keys", 1000, w)?;
    let sc = Scramble::new(ks, c.seed);
    let mut r = Rng::keyed(c.seed, 21, c.start_id);
    let mut off = 0.0f64;
    let mut t = String::new();
    for _ in 0..c.count {
        off += r.exp(rps) * 1000.0;
        let rank = d.sample(&mut r);
        let id = if latest { rank } else { 1 + sc.permute(rank - 1) };
        let op = if r.chance(rr) { "GET" } else { "SET" };
        t.clear();
        let _ = write!(t, "key:{id}");
        s.row_start();
        s.uint(off as u64);
        s.str(op);
        s.str(&t);
        s.row_end();
        if s.failed() {
            break;
        }
    }
    s.finish().map(|_| ())
}

fn long_url(seed: u64, u: u64, t: &mut String) {
    let mut r = Rng::keyed(seed, 22, u);
    t.clear();
    let _ = write!(t, "https://{}/{}/", DOMAINS[r.below(DOMAINS.len() as u64) as usize], PATH_WORDS[r.below(PATH_WORDS.len() as u64) as usize]);
    for _ in 0..1 + r.below(4) {
        t.push_str(SLUG_WORDS[r.below(SLUG_WORDS.len() as u64) as usize]);
        t.push('-');
    }
    let _ = write!(t, "{u}");
    if r.chance(0.2) {
        let _ = write!(t, "?utm_source={}", UTM_SOURCES[r.below(UTM_SOURCES.len() as u64) as usize]);
    }
}

pub fn urls(a: &Args, w: W) -> Result<(), String> {
    let dup = a.f64("dup-rate", 0.0)?;
    let owners = a.count("users", 100_000)?.max(1);
    let since = a.time("since", "2020-01-01")?;
    let until = a.time("until", "2026-01-01")?;
    let (mut s, c) = open(a, &["id", "code", "long_url", "created_at", "owner_id"], "urls", 1000, w)?;
    const SPACE: u64 = 62u64.pow(7);
    if c.start_id.saturating_add(c.count) > SPACE {
        return Err("usage: id range exceeds 62^7 codes".into());
    }
    let sc = Scramble::new(SPACE, c.seed);
    let mut t = String::new();
    for id in c.start_id..c.start_id + c.count {
        let mut r = Rng::keyed(c.seed, 23, id);
        // a duplicate row re-shortens the long URL of a uniformly chosen earlier row
        let u = if id > 1 && r.chance(dup) { 1 + r.below(id - 1) } else { id };
        long_url(c.seed, u, &mut t);
        let mut code = [0u8; 7];
        base62(sc.permute(id), &mut code);
        let created = since + r.below((until - since).max(1) as u64) as i64;
        s.row_start();
        s.uint(id);
        s.str(std::str::from_utf8(&code).unwrap());
        s.str(&t);
        s.ts(created);
        s.uint(1 + r.below(owners));
        s.row_end();
        if s.failed() {
            break;
        }
    }
    s.finish().map(|_| ())
}

const METRICS: &[&str] = &["cpu_util", "mem_util", "disk_io_mbps", "net_rx_mbps", "req_per_sec", "latency_ms", "error_rate", "load1"];

pub fn metrics(a: &Args, w: W) -> Result<(), String> {
    let hosts = a.count("hosts", 10)?.max(1);
    let nm = a.count("metrics", 5)?.max(1);
    let interval = a.duration_ms("interval", 10_000)?.max(1) as i64;
    let start = a.time("start", "2026-01-01")?;
    let anom = a.str("anomaly").map(String::from);
    let (mut s, c) = open(a, &["ts", "host", "metric", "value"], "metrics", 1000, w)?;
    let an = match &anom {
        Some(x) => {
            let dur = |k: &str| super::args::parse_duration_ms(kv(x, k).unwrap_or("0s")).map(|v| v as i64);
            Some((kv(x, "host").ok_or("usage: --anomaly needs host=")?.to_string(), dur("at")?, dur("len")?, kv(x, "kind").unwrap_or("spike").to_string()))
        }
        None => None,
    };
    let per_tick = hosts * nm;
    let mut name = String::new();
    for i in 0..c.count {
        let (tick, k) = (i / per_tick, i % per_tick);
        let (h, m) = (k / nm + 1, k % nm);
        let t_ms = tick as i64 * interval;
        name.clear();
        let _ = write!(name, "h{h}");
        let mut r = Rng::keyed(c.seed, 24, i);
        let base = 20.0 + (mix64(c.seed ^ h * 131 ^ m * 977) % 600) as f64 / 10.0;
        let phase = (mix64(h ^ c.seed) % 628) as f64 / 100.0;
        let at = |ms: i64| base * (1.0 + 0.3 * (std::f64::consts::TAU * ms as f64 / 86_400_000.0 + phase).sin());
        let mut v = at(t_ms) * (1.0 + 0.03 * r.normal());
        if let Some((ah, aat, alen, kind)) = &an {
            if *ah == name && t_ms >= *aat && t_ms < aat + alen {
                v = match kind.as_str() {
                    "drop" => v * 0.05,
                    "stuck" => at(*aat),
                    _ => v * 5.0,
                };
            }
        }
        s.row_start();
        s.ts(start + t_ms / 1000);
        s.str(&name);
        if (m as usize) < METRICS.len() {
            s.str(METRICS[m as usize]);
        } else {
            s.str(&format!("metric_{m}"));
        }
        s.fixed3(v.max(0.0));
        s.row_end();
        if s.failed() {
            break;
        }
    }
    s.finish().map(|_| ())
}

pub fn messages(a: &Args, w: W) -> Result<(), String> {
    let rooms = a.count("rooms", 1000)?.max(1);
    let users = a.count("users", 10_000)?.max(1);
    let rd = dist(a, "room-skew", "zipf:1.1", rooms, false)?;
    let rps = rate(a, 100.0)?;
    let start = a.time("start", "2026-01-01")? * 1000;
    let (mut s, c) = open(a, &["id", "room_id", "sender_id", "ts", "body_len", "body"], "messages", 1000, w)?;
    let sc = Scramble::new(rooms, c.seed);
    let mut body = String::new();
    for id in c.start_id..c.start_id + c.count {
        let mut r = Rng::keyed(c.seed, 25, id);
        let room = 1 + sc.permute(rd.sample(&mut r) - 1);
        let len = (r.lognormal(40.0, 0.8) as usize).clamp(1, 500);
        body.clear();
        while body.len() < len {
            if !body.is_empty() {
                body.push(' ');
            }
            body.push_str(WORDS[r.below(WORDS.len() as u64) as usize]);
        }
        body.truncate(len);
        s.row_start();
        s.uint(id);
        s.uint(room);
        s.uint(1 + r.below(users));
        s.ts_ms(start + ((id - c.start_id) as f64 * 1000.0 / rps) as i64);
        s.uint(len as u64);
        s.str(&body);
        s.row_end();
        if s.failed() {
            break;
        }
    }
    s.finish().map(|_| ())
}

pub fn graph(a: &Args, w: W) -> Result<(), String> {
    let users = a.count("users", 100_000)?.max(2);
    let avg = a.f64("avg-follows", 20.0)?;
    let fd = dist(a, "followee-skew", "zipf:1.1", users, false)?;
    let since = a.time("since", "2020-01-01")?;
    let until = a.time("until", "2026-01-01")?;
    let (mut s, c) = open(a, &["follower_id", "followee_id", "created_at"], "follows", users, w)?;
    let sc = Scramble::new(users, c.seed);
    let mut seen: Vec<u64> = Vec::new();
    for f in c.start_id..c.start_id + c.count {
        let mut r = Rng::keyed(c.seed, 26, f);
        let n = r.poisson(avg).min(users - 1).min(10_000);
        seen.clear();
        let mut tries = 0;
        while (seen.len() as u64) < n && tries < n * 20 + 50 {
            tries += 1;
            let g = 1 + sc.permute(fd.sample(&mut r) - 1);
            if g != f && !seen.contains(&g) {
                seen.push(g);
                s.row_start();
                s.uint(f);
                s.uint(g);
                s.ts(since + r.below((until - since).max(1) as u64) as i64);
                s.row_end();
            }
        }
        if s.failed() {
            break;
        }
    }
    s.finish().map(|_| ())
}

pub fn trace(a: &Args, w: W) -> Result<(), String> {
    let kind = a.str("kind").unwrap_or("shortener").to_string();
    let rps = rate(a, 100.0)?;
    let dur = a.duration_ms("duration", 60_000)? as f64;
    let users = a.count("users", 100_000)?.max(1);
    let keys = a.count("keyspace", 100_000)?.max(1);
    let kd = dist(a, "dist", "zipf:1.1", keys, false)?;
    let ud = dist(a, "user-skew", "zipf:1.1", users, false)?;
    let (mut s, c) = open(a, &["ts_offset_ms", "method", "path", "body_len", "user_id"], "trace", u64::MAX, w)?;
    if !matches!(kind.as_str(), "shortener" | "feed" | "catalog" | "chat" | "payments") {
        return Err(format!("usage: --kind must be shortener|feed|catalog|chat|payments, got '{kind}'"));
    }
    let ksc = Scramble::new(keys, c.seed);
    let usc = Scramble::new(users, c.seed);
    let csc = Scramble::new(62u64.pow(7), c.seed);
    let mut r = Rng::keyed(c.seed, 27, c.start_id);
    let (mut off, mut n) = (0.0f64, 0u64);
    let mut t = String::new();
    loop {
        off += r.exp(rps) * 1000.0;
        if off >= dur || n >= c.count {
            break;
        }
        n += 1;
        let k = 1 + ksc.permute(kd.sample(&mut r) - 1);
        let u = 1 + usc.permute(ud.sample(&mut r) - 1);
        let p = r.below(100);
        t.clear();
        let (m, body): (&str, u64) = match (kind.as_str(), p) {
            ("shortener", 0..=4) => ("POST", { t.push_str("/shorten"); 120 }),
            ("shortener", _) => ("GET", { let mut b = [0u8; 7]; base62(csc.permute(k), &mut b); let _ = write!(t, "/{}", std::str::from_utf8(&b).unwrap()); 0 }),
            ("feed", 0..=79) => ("GET", { let _ = write!(t, "/feed?user={u}"); 0 }),
            ("feed", 80..=89) => ("POST", { t.push_str("/posts"); 280 }),
            ("feed", _) => ("POST", { let _ = write!(t, "/follow/{k}"); 0 }),
            ("catalog", 0..=69) => ("GET", { let _ = write!(t, "/products/{k}"); 0 }),
            ("catalog", 70..=89) => ("GET", { let _ = write!(t, "/search?q={}", SEARCH_TERMS[(k % SEARCH_TERMS.len() as u64) as usize]); 0 }),
            ("catalog", _) => ("GET", { let _ = write!(t, "/categories/{}", CATEGORIES[(k % CATEGORIES.len() as u64) as usize]); 0 }),
            ("chat", 0..=59) => ("POST", { let _ = write!(t, "/rooms/{k}/messages"); 40 + r.below(200) }),
            ("chat", _) => ("GET", { let _ = write!(t, "/rooms/{k}/messages?limit=50"); 0 }),
            (_, 0..=39) => ("POST", { t.push_str("/payments"); 300 }),
            (_, 40..=89) => ("GET", { let _ = write!(t, "/payments/{k}"); 0 }),
            _ => ("POST", { t.push_str("/refunds"); 200 }),
        };
        s.row_start();
        s.uint(off as u64);
        s.str(m);
        s.str(&t);
        s.uint(body);
        s.uint(u);
        s.row_end();
        if s.failed() {
            break;
        }
    }
    let _: &Sink = &s;
    s.finish().map(|_| ())
}

#[cfg(test)]
mod tests {
    use crate::generate::testutil::run_gen;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn deterministic_all() {
        for sub in ["events", "keys", "urls", "metrics", "messages", "graph", "trace"] {
            let x = run_gen(&format!("{sub} --count 300 --seed 3"));
            assert_eq!(x, run_gen(&format!("{sub} --count 300 --seed 3")));
            assert!(x.lines().count() > 10, "{sub}");
        }
    }

    #[test]
    fn urls_unique_codes_and_dups() {
        let out = run_gen("urls --count 20000 --dup-rate 0.3 --no-header");
        let (mut codes, mut longs) = (HashSet::new(), HashSet::new());
        for l in out.lines() {
            let f: Vec<&str> = l.split(',').collect();
            assert_eq!(f[1].len(), 7);
            assert!(codes.insert(f[1].to_string()));
            longs.insert(f[2].to_string());
        }
        let ratio = longs.len() as f64 / 20000.0;
        assert!((0.65..0.78).contains(&ratio), "{ratio}");
    }

    #[test]
    fn keys_skew_and_ratio() {
        let out = run_gen("keys --count 50000 --keyspace 1000 --dist zipf:1.2 --read-ratio 0.9 --no-header");
        let mut c: HashMap<&str, u32> = HashMap::new();
        let mut gets = 0;
        for l in out.lines() {
            let f: Vec<&str> = l.split(',').collect();
            *c.entry(f[2]).or_default() += 1;
            gets += (f[1] == "GET") as u32;
        }
        assert!(*c.values().max().unwrap() > 5000);
        assert!((44_000..46_000).contains(&gets), "{gets}");
        assert!(run_gen("keys --count 100 --dist hotset:0.1:0.9 --keyspace 100").lines().count() == 101);
    }

    #[test]
    fn events_burst_compresses_time() {
        let out = run_gen("events --count 20000 --rate-per-sec 100 --burst at=10s,len=10s,x=20 --no-header");
        let in_burst = out.lines().filter(|l| l.starts_with("2026-01-01T00:00:1")).count();
        assert!(in_burst > 1000, "{in_burst}");
    }

    #[test]
    fn graph_no_self_or_dup() {
        let out = run_gen("graph --users 500 --avg-follows 10 --no-header");
        let mut seen = HashSet::new();
        for l in out.lines() {
            let f: Vec<&str> = l.split(',').collect();
            assert_ne!(f[0], f[1]);
            assert!(seen.insert((f[0].to_string(), f[1].to_string())));
        }
    }

    #[test]
    fn trace_duration_bounds() {
        let out = run_gen("trace --kind feed --rate-per-sec 100 --duration 5s --no-header");
        let n = out.lines().count();
        assert!((350..650).contains(&n), "{n}");
    }
}
