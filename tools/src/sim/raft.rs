//! `sdm sim raft`: deterministic seeded Raft simulator (elections, replication, partitions) with a safety checker.
use super::{parse_duration, Args, Rng};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

const HELP: &str = "usage: sdm sim raft --nodes N --duration D [--partition \"at=5s,len=3s,groups=1|2,3\"]... [--chaos]
                    [--drop P] [--client-interval 100ms] [--seed 42] [--seeds K] [-v]
  Raft (leader election, log replication, commit) on a simulated network: latency 1-5ms, election timeout 150-300ms,
  heartbeat 50ms; nodes are numbered 1..N. --partition can repeat; groups are '|'-separated lists of nodes that can
  talk only inside their group during [at, at+len); unlisted nodes form one more group. --chaos adds random
  partitions; --drop P randomly loses a fraction P of messages. A client submits one command every
  --client-interval to whichever node currently believes it is leader (including stale leaders).
  Safety checker (always on): at most one leader per term; committed entry at an index never differs between nodes
  (state-machine safety); a new leader's log contains every entry committed in earlier terms (leader completeness);
  log matching. Prints elections, terms, leader changes, committed entries, violations (exit code 1 if any).
  --seeds K runs seeds S..S+K-1 and prints a summary (use to check 'no violations across 100 seeds').";

type Entry = (u64, u64); // (term, cmd)
#[derive(Clone, Debug)]
enum Msg {
    Vote { term: u64, lli: usize, llt: u64 },
    VoteResp { term: u64, granted: bool },
    Append { term: u64, prev: usize, pterm: u64, ents: Vec<Entry>, commit: usize },
    AppendResp { term: u64, ok: bool, m: usize },
}
#[derive(Clone, Debug)]
enum Ev { Deliver { from: usize, to: usize, msg: Msg }, Election { n: usize, tmr: u64 }, Beat { n: usize, term: u64 }, Client, Check }
#[derive(PartialEq, Clone, Copy, Debug)]
enum Role { F, C, L }

struct Node {
    term: u64, voted: Option<usize>, log: Vec<Entry>, commit: usize, role: Role, votes: usize, tmr: u64,
    next: Vec<usize>, matched: Vec<usize>,
}

struct Part { at: u64, end: u64, group: Vec<usize> } // group[node] id

struct Sim {
    n: usize, now: u64, rng: Rng, q: BinaryHeap<Reverse<(u64, u64, usize)>>, evs: Vec<Ev>, seq: u64,
    nodes: Vec<Node>, parts: Vec<Part>, drop: f64, cmd: u64,
    leaders: BTreeMap<u64, usize>, committed: BTreeMap<usize, Entry>, viol: Vec<String>,
    elections: u64, leader_changes: u64, msgs: u64, dropped: u64, verbose: bool,
}

impl Sim {
    fn push(&mut self, at: u64, e: Ev) {
        self.seq += 1;
        self.evs.push(e);
        self.q.push(Reverse((at, self.seq, self.evs.len() - 1)));
    }
    fn connected(&self, a: usize, b: usize, t: u64) -> bool {
        self.parts.iter().all(|p| !(p.at <= t && t < p.end) || p.group[a] == p.group[b])
    }
    fn send(&mut self, from: usize, to: usize, msg: Msg) {
        self.msgs += 1;
        if !self.connected(from, to, self.now) || (self.drop > 0.0 && self.rng.f64() < self.drop) { self.dropped += 1; return; }
        let d = 1000 + self.rng.below(4001);
        self.push(self.now + d, Ev::Deliver { from, to, msg });
    }
    fn reset_timer(&mut self, i: usize) {
        self.nodes[i].tmr += 1;
        let g = self.nodes[i].tmr;
        let d = 150_000 + self.rng.below(150_001);
        self.push(self.now + d, Ev::Election { n: i, tmr: g });
    }
    fn step_down(&mut self, i: usize, term: u64) {
        let nd = &mut self.nodes[i];
        if term > nd.term { nd.term = term; nd.voted = None; nd.role = Role::F; }
    }
    fn last(&self, i: usize) -> (usize, u64) {
        let l = &self.nodes[i].log;
        (l.len(), l.last().map_or(0, |e| e.0))
    }
    fn violation(&mut self, s: String) { if self.viol.len() < 20 { self.viol.push(format!("t={}ms {s}", self.now / 1000)); } }

    fn become_leader(&mut self, i: usize) {
        let term = self.nodes[i].term;
        if let Some(&o) = self.leaders.get(&term) { if o != i { self.violation(format!("two leaders in term {term}: {} and {}", o + 1, i + 1)); } }
        self.leaders.insert(term, i);
        self.leader_changes += 1;
        for (idx, e) in self.committed.clone() {
            if self.nodes[i].log.get(idx - 1) != Some(&e) { self.violation(format!("leader {} term {term} lacks committed entry {idx} {:?}", i + 1, e)); }
        }
        let n = self.n;
        let nd = &mut self.nodes[i];
        nd.role = Role::L;
        nd.next = vec![nd.log.len() + 1; n];
        nd.matched = vec![0; n];
        self.cmd += 1;
        let c = self.cmd;
        self.nodes[i].log.push((term, c)); // no-op for the new term
        self.beat(i);
    }
    fn beat(&mut self, i: usize) {
        let term = self.nodes[i].term;
        for j in 0..self.n { if j != i { self.replicate(i, j); } }
        self.push(self.now + 50_000, Ev::Beat { n: i, term });
    }
    fn replicate(&mut self, i: usize, j: usize) {
        let nd = &self.nodes[i];
        let prev = nd.next[j] - 1;
        let pterm = if prev == 0 { 0 } else { nd.log[prev - 1].0 };
        let ents: Vec<Entry> = nd.log[prev..].iter().take(20).cloned().collect();
        let m = Msg::Append { term: nd.term, prev, pterm, ents, commit: nd.commit };
        self.send(i, j, m);
    }
    fn advance_commit(&mut self, i: usize, to: usize) {
        for idx in self.nodes[i].commit + 1..=to {
            let e = self.nodes[i].log[idx - 1];
            if let Some(&o) = self.committed.get(&idx) { if o != e { self.violation(format!("node {} committed {idx}={:?} but {:?} was committed before", i + 1, e, o)); } }
            else { self.committed.insert(idx, e); }
        }
        self.nodes[i].commit = to;
    }
    fn on_msg(&mut self, from: usize, to: usize, msg: Msg) {
        let i = to;
        match msg {
            Msg::Vote { term, lli, llt } => {
                self.step_down(i, term);
                let (mli, mlt) = self.last(i);
                let ok = term == self.nodes[i].term && self.nodes[i].voted.is_none_or(|v| v == from) && (llt > mlt || (llt == mlt && lli >= mli));
                if ok { self.nodes[i].voted = Some(from); self.reset_timer(i); }
                let t = self.nodes[i].term;
                self.send(i, from, Msg::VoteResp { term: t, granted: ok });
            }
            Msg::VoteResp { term, granted } => {
                self.step_down(i, term);
                let nd = &mut self.nodes[i];
                if nd.role == Role::C && term == nd.term && granted {
                    nd.votes += 1;
                    if nd.votes > self.n / 2 { self.become_leader(i); }
                }
            }
            Msg::Append { term, prev, pterm, ents, commit } => {
                self.step_down(i, term);
                let cur = self.nodes[i].term;
                if term < cur { self.send(i, from, Msg::AppendResp { term: cur, ok: false, m: 0 }); return; }
                self.nodes[i].role = Role::F;
                self.reset_timer(i);
                let nd = &mut self.nodes[i];
                if prev > 0 && (nd.log.len() < prev || nd.log[prev - 1].0 != pterm) {
                    self.send(i, from, Msg::AppendResp { term: cur, ok: false, m: 0 });
                    return;
                }
                for (k, e) in ents.iter().enumerate() {
                    let idx = prev + k + 1;
                    if nd.log.len() >= idx { if nd.log[idx - 1].0 != e.0 { nd.log.truncate(idx - 1); nd.log.push(*e); } }
                    else { nd.log.push(*e); }
                }
                let m = prev + ents.len();
                let c = commit.min(m);
                if c > self.nodes[i].commit { self.advance_commit(i, c); }
                self.send(i, from, Msg::AppendResp { term: cur, ok: true, m });
            }
            Msg::AppendResp { term, ok, m } => {
                self.step_down(i, term);
                let nd = &mut self.nodes[i];
                if nd.role != Role::L || term != nd.term { return; }
                if ok {
                    nd.matched[from] = nd.matched[from].max(m);
                    nd.next[from] = nd.matched[from] + 1;
                    let mut c = nd.log.len();
                    while c > nd.commit {
                        if nd.log[c - 1].0 == nd.term && 1 + (0..self.n).filter(|&j| j != i && nd.matched[j] >= c).count() > self.n / 2 { break; }
                        c -= 1;
                    }
                    if c > self.nodes[i].commit { self.advance_commit(i, c); }
                    if self.nodes[i].next[from] <= self.nodes[i].log.len() { self.replicate(i, from); }
                } else {
                    nd.next[from] = (nd.next[from] - 1).max(1);
                    self.replicate(i, from);
                }
            }
        }
    }
    fn check_logs(&mut self) {
        for a in 0..self.n { for b in a + 1..self.n {
            let (la, lb) = (&self.nodes[a].log, &self.nodes[b].log);
            let mut k = la.len().min(lb.len());
            while k > 0 && la[k - 1] != lb[k - 1] { k -= 1; } // last agreeing index
            // log matching: if (idx, term) agree at k, all earlier must agree; find first disagreement below k
            if (0..k).any(|x| la[x] != lb[x]) { self.violation(format!("log matching broken between {} and {}", a + 1, b + 1)); }
        } }
    }
    fn run(&mut self, dur: u64, client: u64) {
        for i in 0..self.n { self.reset_timer(i); }
        self.push(client, Ev::Client);
        self.push(100_000, Ev::Check);
        while let Some(Reverse((t, _, k))) = self.q.pop() {
            if t > dur { break; }
            self.now = t;
            match self.evs[k].clone() {
                Ev::Deliver { from, to, msg } => {
                    if self.connected(from, to, t) {
                        if self.verbose { eprintln!("{:>8}us {}->{} {:?}", t, from + 1, to + 1, msg); }
                        self.on_msg(from, to, msg);
                    } else { self.dropped += 1; }
                }
                Ev::Election { n, tmr } => {
                    if self.nodes[n].tmr == tmr && self.nodes[n].role != Role::L {
                        self.elections += 1;
                        let nd = &mut self.nodes[n];
                        nd.term += 1; nd.role = Role::C; nd.voted = Some(n); nd.votes = 1;
                        let (term, (lli, llt)) = (nd.term, self.last(n));
                        self.reset_timer(n);
                        for j in 0..self.n { if j != n { self.send(n, j, Msg::Vote { term, lli, llt }); } }
                        if self.n == 1 { self.become_leader(n); }
                    }
                }
                Ev::Beat { n, term } => if self.nodes[n].role == Role::L && self.nodes[n].term == term { self.beat(n); },
                Ev::Client => {
                    for i in 0..self.n {
                        if self.nodes[i].role == Role::L {
                            self.cmd += 1;
                            let e = (self.nodes[i].term, self.cmd);
                            self.nodes[i].log.push(e);
                        }
                    }
                    self.push(t + client, Ev::Client);
                }
                Ev::Check => { self.check_logs(); self.push(t + 100_000, Ev::Check); }
            }
        }
        self.check_logs();
    }
}

fn parse_part(spec: &str, n: usize) -> Result<Part, String> {
    let (mut at, mut len, mut groups) = (0.0, 0.0, String::new());
    for tok in spec.split(',') {
        if let Some(v) = tok.strip_prefix("at=") { at = parse_duration(v)?; }
        else if let Some(v) = tok.strip_prefix("len=") { len = parse_duration(v)?; }
        else if let Some(v) = tok.strip_prefix("groups=") { groups = v.into(); }
        else if !tok.is_empty() { groups.push(','); groups.push_str(tok); }
    }
    let mut group = vec![usize::MAX; n];
    for (gi, g) in groups.split('|').enumerate() {
        for x in g.split(',').filter(|x| !x.is_empty()) {
            let id: usize = x.trim().parse().map_err(|_| format!("usage: bad node '{x}' in partition"))?;
            if id == 0 || id > n { return Err(format!("usage: partition node {id} out of 1..{n}")); }
            group[id - 1] = gi;
        }
    }
    Ok(Part { at: (at * 1e6) as u64, end: ((at + len) * 1e6) as u64, group })
}

struct Outcome { sim: Sim }

fn simulate(n: usize, dur: u64, client: u64, specs: &[&str], chaos: bool, drop: f64, seed: u64, verbose: bool) -> Result<Outcome, String> {
    let mut parts = specs.iter().map(|s| parse_part(s, n)).collect::<Result<Vec<_>, _>>()?;
    let mut rng = Rng::new(seed);
    if chaos {
        let mut t = 1_000_000u64;
        while t < dur {
            let len = 500_000 + rng.below(2_500_000);
            let k = 2 + rng.below(2) as usize;
            parts.push(Part { at: t, end: t + len, group: (0..n).map(|_| rng.below(k as u64) as usize).collect() });
            t += len + 500_000 + rng.below(3_000_000);
        }
    }
    let nodes = (0..n).map(|_| Node { term: 0, voted: None, log: vec![], commit: 0, role: Role::F, votes: 0, tmr: 0, next: vec![], matched: vec![] }).collect();
    let mut sim = Sim { n, now: 0, rng: Rng::new(seed ^ 0x5a5a), q: BinaryHeap::new(), evs: vec![], seq: 0, nodes, parts, drop,
        cmd: 0, leaders: BTreeMap::new(), committed: BTreeMap::new(), viol: vec![], elections: 0, leader_changes: 0, msgs: 0, dropped: 0, verbose };
    sim.run(dur, client);
    Ok(Outcome { sim })
}

pub fn run(a: Args) -> Result<(), String> {
    if a.help() {
        println!("{HELP}");
        return Ok(());
    }
    let n = a.count_or("nodes", 5)? as usize;
    if !(1..=9).contains(&n) { return Err("usage: --nodes must be 1..9".into()); }
    let dur = (a.dur_or("duration", 30.0)? * 1e6) as u64;
    let client = ((a.dur_or("client-interval", 0.1)? * 1e6) as u64).max(1000);
    let specs = a.all("partition");
    let (chaos, drop, seed) = (a.flag("chaos"), a.f64_or("drop", 0.0)?, a.seed()?);
    let seeds = a.count_or("seeds", 1)?;
    let mut bad = 0;
    let (mut el, mut lc, mut cm) = (0, 0, 0);
    for s in seed..seed + seeds {
        let o = simulate(n, dur, client, &specs, chaos, drop, s, a.flag("v") && seeds == 1)?.sim;
        let maxterm = o.nodes.iter().map(|x| x.term).max().unwrap();
        let commits = o.committed.len();
        el += o.elections; lc += o.leader_changes; cm += commits;
        if !o.viol.is_empty() { bad += 1; for v in &o.viol { println!("seed {s}: VIOLATION {v}"); } }
        if seeds == 1 {
            println!("nodes={n} duration={}s seed={s}", dur as f64 / 1e6);
            println!("elections_started={} leaders_elected={} max_term={maxterm}", o.elections, o.leader_changes);
            println!("terms_with_leader={} committed_entries={commits} messages={} dropped={}", o.leaders.len(), o.msgs, o.dropped);
            println!("final_terms={:?} commit_index={:?} log_len={:?}", o.nodes.iter().map(|x| x.term).collect::<Vec<_>>(),
                o.nodes.iter().map(|x| x.commit).collect::<Vec<_>>(), o.nodes.iter().map(|x| x.log.len()).collect::<Vec<_>>());
        }
    }
    if seeds > 1 { println!("seeds={seeds} from={seed} elections={el} leaders_elected={lc} committed_entries={cm} seeds_with_violations={bad}"); }
    println!("safety_violations={}", if bad == 0 { "none".to_string() } else { bad.to_string() });
    if bad > 0 { return Err("safety violation detected".into()); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_across_seeds_and_makes_progress() {
        for s in 0..30 {
            let o = simulate(5, 20_000_000, 100_000, &["at=5s,len=3s,groups=1|2,3"], true, 0.05, s, false).unwrap().sim;
            assert!(o.viol.is_empty(), "seed {s}: {:?}", o.viol);
        }
        let o = simulate(5, 20_000_000, 100_000, &[], false, 0.0, 1, false).unwrap().sim;
        assert!(o.committed.len() > 100 && o.leaders.len() >= 1);
    }
}
