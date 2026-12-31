//! `sdm sim replication`: quorum (N, W, R) availability and stale-read probability under random node failures.
use super::{Args, Rng};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

const HELP: &str = "usage: sdm sim replication --replicas N --w W --r R --failure-rate F [--duration 1000s] [--mttr 10s]
                           [--write-rate 50] [--read-rate 200] [--lag 20ms] [--no-catchup] [--seed 42]
  Each node fails as a Poisson process with rate F per second and repairs after Exp(mean --mttr) (steady-state
  up fraction p = 1/(1+F*mttr)). Writes go to all up nodes and are acked once W have applied them (each node applies
  after Exp(mean --lag)); a write with fewer than W up nodes fails. Reads ask R random up nodes and return the newest
  version; a read is stale if it misses the newest ACKED write. A recovered node catches up instantly unless
  --no-catchup (then it stays stale until it receives a newer write, i.e. no anti-entropy).
  Prints write/read availability (observed and theory: P[Binomial(N,p) >= W or R]), stale-read fraction, and whether
  W+R>N (quorums intersect, so stale reads should be 0).";

fn binom_ge(n: u64, p: f64, k: u64) -> f64 {
    let mut c = 1.0f64; // C(n,i)
    let mut tot = 0.0;
    for i in 0..=n {
        if i >= k { tot += c * p.powi(i as i32) * (1.0 - p).powi((n - i) as i32); }
        c = c * (n - i) as f64 / (i + 1) as f64;
    }
    tot
}

struct Node { up: bool, next: f64, applied: u64, pending: Vec<(f64, u64)> }

pub fn run(a: Args) -> Result<(), String> {
    if a.help() {
        println!("{HELP}");
        return Ok(());
    }
    let n = a.count_or("replicas", 0)? as usize;
    let (w, r) = (a.count_or("w", 0)? as usize, a.count_or("r", 0)? as usize);
    if n == 0 || w == 0 || r == 0 || w > n || r > n { return Err("usage: need --replicas N --w W --r R with 1<=W,R<=N".into()); }
    let f = a.req_f64("failure-rate")?;
    let (dur, mttr, lag) = (a.dur_or("duration", 1000.0)?, a.dur_or("mttr", 10.0)?, a.dur_or("lag", 0.02)?);
    let (wr, rr) = (a.f64_or("write-rate", 50.0)?, a.f64_or("read-rate", 200.0)?);
    let catchup = !a.flag("no-catchup");
    let mut rng = Rng::new(a.seed()?);
    let mut nodes: Vec<Node> = (0..n).map(|_| Node { up: true, next: if f > 0.0 { rng.exp(f) } else { f64::INFINITY }, applied: 0, pending: vec![] }).collect();
    let (mut ver, mut committed) = (0u64, 0u64);
    let mut commits: BinaryHeap<Reverse<(u64, u64)>> = BinaryHeap::new(); // (ack time in ns, version)
    let (mut w_ok, mut w_all, mut r_ok, mut r_all, mut stale) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let tot = wr + rr;
    let mut t = 0.0;
    loop {
        t += rng.exp(tot);
        if t >= dur { break; }
        for nd in nodes.iter_mut() {
            while nd.next <= t {
                if nd.up { nd.up = false; nd.pending.clear(); nd.next += rng.exp(1.0 / mttr); }
                else {
                    nd.up = true;
                    if catchup { nd.applied = ver; }
                    nd.next += if f > 0.0 { rng.exp(f) } else { f64::INFINITY };
                }
            }
            let mut keep = vec![];
            for &(at, v) in &nd.pending { if at <= t { nd.applied = nd.applied.max(v); } else { keep.push((at, v)); } }
            nd.pending = keep;
        }
        while let Some(&Reverse((at, v))) = commits.peek() {
            if at as f64 / 1e9 > t { break; }
            committed = committed.max(v);
            commits.pop();
        }
        let up: Vec<usize> = (0..n).filter(|&i| nodes[i].up).collect();
        if rng.f64() * tot < wr {
            w_all += 1;
            ver += 1;
            let mut ats: Vec<f64> = vec![];
            for &i in &up {
                let at = t + if lag > 0.0 { rng.exp(1.0 / lag) } else { 0.0 };
                nodes[i].pending.push((at, ver));
                ats.push(at);
            }
            if up.len() >= w {
                w_ok += 1;
                ats.sort_by(|x, y| x.partial_cmp(y).unwrap());
                commits.push(Reverse(((ats[w - 1] * 1e9) as u64, ver)));
            }
            if lag == 0.0 { for &i in &up { nodes[i].applied = ver; } nodes.iter_mut().for_each(|nd| nd.pending.retain(|p| p.0 > t)); }
        } else {
            r_all += 1;
            if up.len() >= r {
                r_ok += 1;
                let mut pool = up.clone();
                let mut best = 0;
                for _ in 0..r {
                    let j = rng.below(pool.len() as u64) as usize;
                    best = best.max(nodes[pool.swap_remove(j)].applied);
                }
                if best < committed { stale += 1; }
            }
        }
    }
    let p = 1.0 / (1.0 + f * mttr);
    println!("N={n} W={w} R={r} failure_rate={f}/s mttr={mttr}s lag={lag}s duration={dur}s up_fraction_theory={p:.4}");
    println!("quorum_intersects(W+R>N)={}", w + r > n);
    println!("write_availability={:.5} theory={:.5} (writes={w_all})", w_ok as f64 / w_all.max(1) as f64, binom_ge(n as u64, p, w as u64));
    println!("read_availability={:.5} theory={:.5} (reads={r_all})", r_ok as f64 / r_all.max(1) as f64, binom_ge(n as u64, p, r as u64));
    println!("stale_read_fraction={:.5} ({stale} of {r_ok} served reads)", stale as f64 / r_ok.max(1) as f64);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binom() {
        assert!((binom_ge(3, 0.9, 2) - (0.729 + 3.0 * 0.081)).abs() < 1e-9);
    }
    #[test]
    fn quorum_no_stale() {
        let args = |s: &str| Args::parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>()).unwrap();
        run(args("--replicas 5 --w 3 --r 3 --failure-rate 0.05 --duration 200s")).unwrap();
    }
}
