//! `sdm sim queue`: discrete-event M/M/c, M/G/c, M/M/c/K simulator (FIFO) with textbook theory for comparison.
use super::{percentile, Args, Rng};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};

const HELP: &str = "usage: sdm sim queue --arrival-rate L --service-rate MU [--servers C] [--service-dist exp|const|lognormal:SIGMA]
                      [--queue-limit K] [--duration 1000s] [--warmup 10%-of-duration] [--seed 42]
  L        arrivals per second (Poisson); MU service rate per server per second (mean service time 1/MU)
  C        parallel servers (default 1); one FIFO queue
  K        maximum number WAITING (not in service); arrivals finding K waiting are dropped (M/M/c/K style)
  lognormal:SIGMA  lognormal service times with the same mean 1/MU (coefficient of variation sqrt(exp(SIGMA^2)-1))
Prints utilization, wait and sojourn statistics (ms), drop rate, and theory where a closed form exists
(M/M/c exact via Erlang C; M/G/1 exact via Pollaczek-Khinchine; M/G/c Allen-Cunneen approximation).";

#[derive(Clone, Copy)]
enum Dist {
    Exp,
    Const,
    LogN(f64),
}

impl Dist {
    fn cv2(self) -> f64 {
        match self {
            Dist::Exp => 1.0,
            Dist::Const => 0.0,
            Dist::LogN(s) => (s * s).exp() - 1.0,
        }
    }
    fn sample(self, rng: &mut Rng, mean: f64) -> f64 {
        match self {
            Dist::Exp => rng.exp(1.0 / mean),
            Dist::Const => mean,
            Dist::LogN(s) => (mean.ln() - s * s / 2.0 + s * rng.normal()).exp(),
        }
    }
}

/// Erlang C: probability an arrival must wait in M/M/c with offered load a = lambda/mu (requires a < c).
fn erlang_c(c: usize, a: f64) -> f64 {
    let mut term = 1.0; // a^k / k!
    let mut sum = 1.0;
    for k in 1..c {
        term *= a / k as f64;
        sum += term;
    }
    let last = term * a / c as f64; // a^c / c!
    let rho = a / c as f64;
    let top = last / (1.0 - rho);
    top / (sum + top)
}

pub fn run(a: Args) -> Result<(), String> {
    if a.help() {
        println!("{HELP}");
        return Ok(());
    }
    let lambda = a.req_f64("arrival-rate")?;
    let mu = a.req_f64("service-rate")?;
    let c = a.count_or("servers", 1)? as usize;
    let duration = a.dur_or("duration", 1000.0)?;
    let seed = a.seed()?;
    if lambda <= 0.0 || mu <= 0.0 || c == 0 || duration <= 0.0 {
        return Err("usage: arrival-rate, service-rate, servers and duration must be positive".into());
    }
    let dist = match a.str_or("service-dist", "exp") {
        "exp" => Dist::Exp,
        "const" => Dist::Const,
        s if s.starts_with("lognormal:") => {
            let sig: f64 = s[10..].parse().map_err(|_| format!("usage: bad lognormal sigma in '{s}'"))?;
            if sig < 0.0 {
                return Err("usage: lognormal sigma must be >= 0".into());
            }
            Dist::LogN(sig)
        }
        s => return Err(format!("usage: unknown --service-dist '{s}'")),
    };
    let limit: Option<usize> = match a.get("queue-limit") {
        None => None,
        Some(s) => Some(super::parse_count(s).map_err(|e| format!("usage: --queue-limit: {e}"))? as usize),
    };
    let warm = match a.get("warmup") {
        None => duration * 0.1,
        Some(s) if s.ends_with('%') => duration * s[..s.len() - 1].parse::<f64>().map_err(|_| "usage: bad --warmup")? / 100.0,
        Some(_) => a.dur_or("warmup", 0.0)?,
    };
    if warm >= duration {
        return Err("usage: warmup must be shorter than duration".into());
    }

    let mut rng = Rng::new(seed);
    let mean_s = 1.0 / mu;
    // Min-heap of server-free times (non-negative f64 bit patterns order like the floats).
    let mut free: BinaryHeap<Reverse<u64>> = (0..c).map(|_| Reverse(0f64.to_bits())).collect();
    let mut waiting: VecDeque<f64> = VecDeque::new(); // start times of admitted, not yet started customers
    let mut waits: Vec<f64> = Vec::new();
    let mut sojs: Vec<f64> = Vec::new();
    let (mut arrived, mut dropped, mut busy) = (0u64, 0u64, 0.0f64);
    let mut t = 0.0;
    loop {
        t += rng.exp(lambda);
        if t >= duration {
            break;
        }
        let measured = t >= warm;
        if measured {
            arrived += 1;
        }
        while let Some(&s) = waiting.front() {
            if s <= t {
                waiting.pop_front();
            } else {
                break;
            }
        }
        let min_free = f64::from_bits(free.peek().unwrap().0);
        let start;
        if min_free <= t {
            start = t;
        } else {
            if let Some(k) = limit
                && waiting.len() >= k
            {
                if measured {
                    dropped += 1;
                }
                continue;
            }
            start = min_free;
            waiting.push_back(start);
        }
        let svc = dist.sample(&mut rng, mean_s);
        free.pop();
        free.push(Reverse((start + svc).to_bits()));
        if measured {
            waits.push((start - t) * 1000.0);
            sojs.push((start - t + svc) * 1000.0);
            busy += svc;
        }
    }
    let window = duration - warm;
    let served = waits.len() as u64;
    let mean = |v: &[f64]| if v.is_empty() { f64::NAN } else { v.iter().sum::<f64>() / v.len() as f64 };
    let (mw, ms) = (mean(&waits), mean(&sojs));
    waits.sort_by(|x, y| x.partial_cmp(y).unwrap());
    sojs.sort_by(|x, y| x.partial_cmp(y).unwrap());
    let rho = lambda / (c as f64 * mu);
    let kind = match (dist, limit) {
        (Dist::Exp, None) => format!("M/M/{c}"),
        (Dist::Exp, Some(k)) => format!("M/M/{c}/{}", c + k),
        (_, None) => format!("M/G/{c}"),
        (_, Some(k)) => format!("M/G/{c}/{}", c + k),
    };
    println!("model: {kind}  lambda={lambda}/s  mu={mu}/s per server  servers={c}  offered_rho={rho:.4}  seed={seed}");
    println!("window_s: {window:.1} (warmup {warm:.1}s excluded)");
    println!("arrivals: {arrived}  served: {served}  dropped: {dropped}  drop_rate: {:.5}", dropped as f64 / arrived.max(1) as f64);
    println!("utilization: {:.4}", busy / (c as f64 * window));
    println!("throughput_per_s: {:.2}", served as f64 / window);
    println!("wait_ms:    mean={mw:.3} p50={:.3} p90={:.3} p99={:.3} p999={:.3} max={:.3}", percentile(&waits, 50.0), percentile(&waits, 90.0), percentile(&waits, 99.0), percentile(&waits, 99.9), percentile(&waits, 100.0));
    println!("sojourn_ms: mean={ms:.3} p50={:.3} p90={:.3} p99={:.3} p999={:.3} max={:.3}", percentile(&sojs, 50.0), percentile(&sojs, 90.0), percentile(&sojs, 99.0), percentile(&sojs, 99.9), percentile(&sojs, 100.0));
    println!("little_L (lambda_eff * W): {:.4}", served as f64 / window * ms / 1000.0);
    if limit.is_none() && rho < 1.0 {
        let aload = lambda / mu;
        let wq_mmc = erlang_c(c, aload) / (c as f64 * mu - lambda);
        let (wq, note) = match (dist, c) {
            (Dist::Exp, _) => (wq_mmc, "exact (Erlang C)"),
            (d, 1) => (lambda * (1.0 + d.cv2()) / (mu * mu) / (2.0 * (1.0 - rho)), "exact (Pollaczek-Khinchine)"),
            (d, _) => (wq_mmc * (1.0 + d.cv2()) / 2.0, "approximate (Allen-Cunneen)"),
        };
        println!("theory ({note}): mean_wait_ms={:.3} mean_sojourn_ms={:.3} L={:.4}", wq * 1000.0, (wq + mean_s) * 1000.0, lambda * (wq + mean_s));
        println!("relative_error_sojourn: {:+.2}%", (ms / ((wq + mean_s) * 1000.0) - 1.0) * 100.0);
    } else if limit.is_some() {
        println!("theory: n/a for finite queue in this tool (see M/M/c/K formulas in the lesson)");
    } else {
        println!("theory: unstable (rho >= 1): queue grows without bound; reported means depend on the duration");
    }
    Ok(())
}
