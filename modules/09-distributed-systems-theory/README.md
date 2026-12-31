# Module 09: Distributed systems theory and coordination

A distributed system is one in which the failure of a computer you did not know existed can render your own
computer unusable (Lamport's quip, circa 1987). The rest of this curriculum treats the network as a pipe that
is occasionally slow. This module treats it as what it is: an adversary that can delay, drop, duplicate and
reorder messages, whose peers can pause for 30 seconds without crashing, and whose clocks disagree by an
amount you can bound only with effort. Everything that looks like magic in production infrastructure (leader
election, distributed locks, replicated databases, exactly-once pipelines) is a disciplined response to those
facts. You will learn the disciplines, the proofs behind them, and the exact conditions under which each one
breaks.

Companion files (written alongside this lesson): `labs.md` (8 hands-on labs), `project.md` (a Raft-replicated
key-value store with a partition/crash harness and a linearizability checker), `drills.md` (reasoning and
estimation drills), `review.md` (self-check and interview prompts).

## 1. Why it matters, and what goes wrong without it

Any system with two machines that must agree on something (who is the leader, whether a payment happened,
which write is latest) faces the same small set of problems. Teams that skip the theory rediscover it as
incidents:

* **Split brain.** A leader's lease expires while it is stalled in a 20-second garbage-collection pause. A new
  leader is elected. The old one wakes up, believes it is still leader, and both write to the same storage.
  Two primaries accepted conflicting writes; reconciliation takes days. This exact shape has caused real data
  corruption in lock-based systems and is the central story of section 9.
* **The clock that went backwards.** A last-write-wins store resolves conflicting writes by wall-clock
  timestamp. One node's clock is 4 s fast; its writes win every conflict for 4 s after any other node's write,
  silently discarding newer data. Nothing errors. On 1 January 2017 a leap second made `time.Now()` differences
  go negative in a widely deployed DNS service at Cloudflare (a Go program that assumed wall time is
  monotonic); the lesson generalizes.
* **The flapping failure detector.** A 3-second heartbeat timeout is fine until a cross-AZ link adds 4 s of
  jitter during a deploy. The cluster declares healthy nodes dead, rebalances data, the rebalancing adds load,
  more nodes miss heartbeats, and the cluster eats itself (a metastable failure, module 10).
* **Duplicate side effects.** A client times out and retries a charge. The first request had succeeded. The
  customer is charged twice because nobody told you that "timeout" means "unknown", not "failed".
* **The consensus system you did not need, or needed and faked.** A team builds leader election on a Redis
  `SET NX PX` and a cron job. It works for 14 months, then corrupts an inventory table during a failover.

The staff-level skill is not memorizing Raft. It is being able to say, for any proposed coordination
mechanism: *what does it assume about time and failure, what happens when that assumption is violated, and
what does the resource being protected do to stay safe regardless?*

## 2. Mental model: two nodes, one wire, no truth

Hold three images.

**Image 1: the isolated room.** Each node sits in a sealed room. It can pass notes under the door, but notes
may be lost, delayed arbitrarily, delivered twice, or delivered out of order. A node that stops answering is
indistinguishable from a node that is slow, a node whose reply was lost, or a node that is partitioned from you
but talking to everyone else. There is no global clock on the wall; each room has its own watch, and the
watches drift.

**Image 2: safety versus liveness.** Every correctness property is one of two kinds. *Safety*: nothing bad
ever happens (two leaders in one term; two different values chosen; a read returning an older value than one
already returned). *Liveness*: something good eventually happens (a leader is eventually elected; a request
eventually completes). A safety violation has a finite counterexample (a trace you can print). A liveness
violation does not; you can only say "not yet." Good distributed protocols make safety unconditional (holds
under any delay, loss, crash, or clock error) and make liveness conditional on timing behaving well enough.
That asymmetry organizes the whole module: **be safe always, be live when the network cooperates.**

**Image 3: the lease of authority.** Authority in a distributed system is a time-bounded claim ("I am leader
until T"). The claim is checked by *someone else* (the resource, a quorum) using *their own* information. The
holder's belief about its own authority is never evidence. Section 9 is this sentence expanded.

```mermaid
flowchart LR
    A[Application invariants<br/>one leader, no lost writes,<br/>no double charge] --> B[Coordination primitives<br/>leases, locks, consensus,<br/>transactions]
    B --> C[System model assumptions<br/>bounded delay? bounded drift?<br/>crash-only? Byzantine?]
    C --> D[Physical reality<br/>packet loss, GC pauses, VM steals,<br/>clock drift, disk stalls]
```

Read the diagram bottom-up when diagnosing incidents (what physical event violated which assumption) and
top-down when designing (which invariant needs which primitive).

## 3. Fallacies and failure models

### 3.1 The eight fallacies

Peter Deutsch and colleagues at Sun listed these in the 1990s; James Gosling added the eighth. Each is a bug
class, not trivia:

| Fallacy | What breaks when you believe it | Defense |
|---|---|---|
| The network is reliable | Missing replies treated as failures; no retries, or unsafe retries | Timeouts, idempotent operations, acks you can interpret |
| Latency is zero | N+1 remote calls in a loop; sync call chains with multiplied tail latency | Batch, parallelize, budget per hop (module 02 tail math) |
| Bandwidth is infinite | Chatty protocols; full-state transfers at every heartbeat | Delta sync, compression, snapshots with chunking |
| The network is secure | Unauthenticated internal RPC; spoofed peers in gossip | mTLS, authenticated membership (module 13) |
| Topology does not change | Hardcoded IPs; caches of node lists never refreshed | Discovery, membership protocols (section 12) |
| There is one administrator | Cross-team deploys with incompatible versions; config drift | Versioned protocols, rolling upgrades, compatibility tests |
| Transport cost is zero | Serialization CPU, cross-AZ and egress bills | Measure bytes per request; locality-aware routing |
| The network is homogeneous | A 1 Gbit link or a slow JVM in the quorum sets the pace | Per-peer timeouts and queues; hedging |

### 3.2 Failure models, from benign to hostile

A *failure model* is the set of behaviours you promise to tolerate. Weaker models are cheaper; stronger
models cost more nodes and more rounds.

| Model | Node behaviour | Tolerates with consensus | Typical example |
|---|---|---|---|
| Fail-stop | Halts, and everyone can detect it reliably | `f` of `2f+1` | Idealized; rarely true |
| Crash (crash-stop) | Halts, detection is unreliable (timeouts) | `f` of `2f+1` | Process killed, power loss |
| Crash-recovery | Halts, may restart with durable state intact and volatile state lost | `f` of `2f+1`, needs durable `term`/`votedFor`/log | Raft, Paxos as deployed |
| Omission | Drops some sent or received messages | usually folded into crash + lossy network | Full buffers, firewall rules |
| Timing/performance | Responds, but late | Not tolerable by safety alone; handled by timeouts for liveness | Overloaded node, GC |
| Byzantine | Arbitrary, including lying and colluding | `f` of `3f+1` (PBFT-style) | Bit flips, bugs, malicious operators, blockchains |

Raft, Paxos, ZooKeeper, etcd and nearly all "enterprise" replication assume crash-recovery. They are *not*
safe against a node that returns corrupt data, forges votes, or has a wrong clock that it acts on for safety.
That is a deliberate trade: Byzantine tolerance needs `3f+1` replicas and `O(n^2)` messages in classical
protocols (Castro and Liskov's PBFT, 1999), and most datacenters decide a disk checksum plus authentication
covers the realistic cases.

### 3.3 Partial failure and gray failure

The defining property of distributed failure is that it is **partial**: some components fail while others
continue, and you often cannot tell which. Three sub-cases to keep distinct:

1. **Unreachable but alive.** A network partition. Both sides think the other died.
2. **Reachable but unresponsive.** A stalled process: GC pause, `SIGSTOP`, VM live migration, swap storm, CPU
   steal, a disk `fsync` stalled for 10 s. It resumes later with its state and beliefs intact. Pauses of tens
   of seconds are documented in production for JVM stop-the-world collections and VM migrations; the exact
   figure depends on the runtime and platform, so measure.
3. **Gray failure.** Described by Huang and colleagues (Microsoft Research, "Gray Failure: The Achilles' Heel
   of Cloud-Scale Systems", HotOS 2017): a component is degraded such that *the failure detector reports
   healthy while applications see failure*. A node answers health checks (cheap path) but its disk is failing
   (real path). A switch drops 2% of packets only on large flows. Differential observability is the
   signature: the health checker and the application disagree. Defense: health checks that exercise the real
   path, peer-reported health, end-to-end SLIs (module 12), and outlier ejection (module 07).

The consequence for protocol design: **a timeout is a guess, never a fact.** After a timeout the operation
may have (a) not arrived, (b) arrived and not executed, (c) executed and the reply was lost, (d) be still
queued and execute later. Section 15 turns this into the exactly-once discussion.

## 4. System models, FLP, and CAP

### 4.1 Synchrony models

Before you can prove a protocol correct you must state the timing assumptions.

| Model | Assumption | Consequence |
|---|---|---|
| Synchronous | Known bounds on message delay, processing time, clock drift | Failure detection is perfect (silence beyond the bound means crash). Consensus is easy. Almost never true in practice. |
| Asynchronous | No bounds at all. A slow node is indistinguishable from a crashed one | Honest model of the internet. Consensus is *impossible* to guarantee deterministically (FLP) |
| Partially synchronous (Dwork, Lynch, Stockmeyer, 1988) | Bounds exist but are unknown, or hold only after an unknown "global stabilization time" | Safe always; live once the system stabilizes. This is what Paxos and Raft assume |

### 4.2 FLP and what it implies in practice

Fischer, Lynch and Paterson (1985, "Impossibility of Distributed Consensus with One Faulty Process") proved:
in a fully asynchronous system where even **one** process may crash, no deterministic protocol can guarantee
that all non-faulty processes decide in bounded time. The proof constructs an infinite schedule that keeps the
system perpetually "bivalent" (able to still decide either value) by delaying one critical message.

What FLP does **not** say: it does not say consensus is impossible, that Raft is broken, or that you should
fear it. It says you cannot have *all three* of safety, guaranteed termination, and zero timing assumptions.
Real systems escape in one of three ways:

1. **Partial synchrony + timeouts** (Paxos, Raft, Zab, Viewstamped Replication): safety never depends on
   timing; liveness requires that eventually some node stays leader long enough, which holds when delays are
   bounded for a few round trips. Randomized election timeouts break the symmetry that FLP's adversary exploits.
2. **Randomization** (Ben-Or, 1983): terminate with probability 1.
3. **Unreliable failure detectors** (Chandra and Toueg, 1996): add an oracle that is eventually accurate.
   A timeout-based heartbeat detector is exactly such an oracle.

Practical reading: when a Raft cluster loses a majority, or when delays exceed the election timeout
persistently, it **stops making progress but does not corrupt data**. That is the correct behaviour and FLP
says it is unavoidable. Monitor "no leader for > X seconds" as a first-class alert.

Related and often confused: the **Two Generals problem** shows no protocol over a lossy channel lets two parties
reach *common knowledge* that both will attack; every ack needs an ack. It is why "exactly-once delivery" is
a myth (section 15) and why 2PC needs durable logs and a recovery protocol, not just more messages.

### 4.3 CAP, stated precisely

Brewer's conjecture (2000), proved by Gilbert and Lynch (2002), with formal definitions that differ from folk
usage:

* **C** is *linearizability* (section 11), not "ACID consistency".
* **A** means *every request to a non-failed node eventually gets a non-error response*, not "high uptime".
* **P** means the network may drop arbitrarily many messages between nodes.

Theorem: during a partition, a service cannot be both C and A. Since partitions are not optional in a network
you do not control, the real choice is: **when partitioned, refuse some requests (CP) or return possibly stale
or divergent answers (AP).** When there is no partition, both are available; the trade then is latency versus
consistency, which Abadi's PACELC formulation (2012) names: if Partition, choose A or C; Else, choose Latency or
Consistency. Examples (all stated at the level of default or documented design intent): Raft-based stores
such as etcd and Consul are CP (a minority partition cannot serve linearizable operations); Dynamo-style
systems such as Cassandra and Riak are designed to favor availability and offer tunable consistency.
CAP says nothing about behaviour when no partition exists, nothing about consistency models weaker than
linearizability, and nothing about latency. Use it to answer one question: what does each side of a partition
do?

## 5. Time and clocks

### 5.1 Two kinds of clock

| Clock | API (Linux, Rust) | Guarantee | Use for | Never use for |
|---|---|---|---|---|
| Time-of-day (wall) | `CLOCK_REALTIME`, `SystemTime` | Approximates UTC; can jump forward or backward (NTP step, manual set, leap second, VM resume) | Timestamps shown to humans, log correlation | Measuring durations, timeouts, lease expiry on its own |
| Monotonic | `CLOCK_MONOTONIC`, `Instant` | Never goes backwards on one machine; rate may be slewed by NTP; meaningless across machines and reboots | Timeouts, elapsed time, lease timers | Comparing events across machines |

A monotonic clock on machine A tells you nothing about machine B. That single sentence defeats half of all
naive distributed lock designs.

### 5.2 Drift, skew, and what NTP gives you

* **Drift** is the rate error of a local oscillator. Commodity quartz crystals are on the order of 10 to 200
  ppm (parts per million), varying with temperature. At 200 ppm a clock gains or loses about 17.3 s per day
  (`200e-6 * 86400`); at 10 ppm about 0.86 s per day. Google's Spanner paper assumes a worst-case local
  drift of 200 ppm.
* **Skew** is the instantaneous offset between two clocks.
* **NTP** estimates offset from round-trip samples: with client send `t0`, server receive `t1`, server send
  `t2`, client receive `t3`, offset is `((t1 - t0) + (t2 - t3)) / 2` and round-trip delay is
  `(t3 - t0) - (t2 - t1)`. The error is bounded by half the round-trip asymmetry, so *asymmetric routes
  produce irreducible error*. Typical accuracy (approximate; depends on path and configuration) is
  sub-millisecond to a few milliseconds on a well-run LAN against a local source, and tens of milliseconds
  over the public internet. PTP with hardware timestamping reaches microseconds or better.
* **Step versus slew.** `ntpd` by default slews (adjusts rate, at most 500 ppm) for small offsets and steps
  (jumps) when the offset exceeds 128 ms by default. A step moves `CLOCK_REALTIME` instantly, backwards or
  forwards; `CLOCK_MONOTONIC` is not stepped (it can be slewed). `chrony` behaves similarly with its own
  configurable limits. A VM paused for minutes and resumed will see a large step unless the guest tools
  resynchronize first.
* **Leap seconds.** A leap second is either inserted (23:59:60) or "smeared" over many hours by some operators
  (Google and AWS publish smearing time services). Mixing smeared and non-smeared sources in one fleet creates
  skew of up to 0.5 s during the smear window.

Rule of thumb for design: assume wall clocks on different machines can differ by anywhere from 1 ms to several
seconds, and *occasionally* much more (misconfigured NTP, dead battery, VM resume), unless you have measured
and monitored it (`chronyc tracking`, `ntpq -p`, the `node_timex_offset_seconds` metric from the Prometheus
node exporter). Lab 2 makes you measure and abuse it.

### 5.3 What wall-clock ordering gets wrong

Last-write-wins (LWW) by timestamp: replica X (clock +4 s) accepts `v=A` at real time 100; replica Y (accurate)
accepts `v=B` at real time 102 (stamped 102). X's write is stamped 104 and wins, although B was later in real
time and a user may have *seen* B overwrite A. Fixes: logical clocks that respect causality (next section),
single-writer-per-key designs, or a bounded-uncertainty clock with commit wait (TrueTime). Cassandra uses
LWW with client or coordinator timestamps by default for cell-level conflict resolution; it is a well-known
reason to run tight NTP on those clusters.

## 6. Ordering events without trusting clocks

Lamport's 1978 paper "Time, Clocks, and the Ordering of Events in a Distributed System" defines
**happens-before** (`a -> b`): (1) if `a` and `b` are events on one process and `a` is first, `a -> b`; (2) if
`a` sends a message and `b` receives it, `a -> b`; (3) transitive closure. If neither `a -> b` nor `b -> a`,
the events are **concurrent** (`a || b`). Concurrent is *not* "simultaneous"; it means "causally unrelated."

### 6.1 Lamport clocks

One integer per process. Increment on every event; stamp outgoing messages; on receipt set
`L = max(L, msg.L) + 1`. Guarantee: `a -> b` implies `L(a) < L(b)`. The converse fails: `L(a) < L(b)` does
not imply `a -> b`. To get a *total* order (needed to implement a replicated state machine or a mutual-exclusion
queue as Lamport's paper does), break ties by process id: order by `(L, pid)`. Cost: 8 bytes per message. Use
when you need a consistent total order *consistent with causality*; do not use when you need to *detect*
concurrency.

### 6.2 Vector clocks

One counter per process (a vector of length `n`). Local event: `V[i] += 1`. On receive: pointwise max with
the message's vector, then `V[i] += 1`. Compare: `V1 <= V2` iff every component `<=`. Then
`a -> b` **iff** `V(a) < V(b)`, and `a || b` iff neither dominates. So vector clocks *characterize*
causality exactly, at the price of `O(n)` space per timestamp, where `n` is the number of writers (clients,
if clients write), which grows without bound unless you prune or use *dotted version vectors* (as Riak
does) to keep it bounded by replica count. Dynamo (DeCandia et al., 2007) used vector clocks to detect
conflicting versions of a shopping cart and return all siblings to the client for application-level merge.
Dynamo's paper also notes that it truncates old entries when the vector grows too large, which can reintroduce
false conflicts.

### 6.3 Hybrid logical clocks (HLC)

Kulkarni, Demirbas, Madeppa, Avva and Leone ("Logical Physical Clocks", 2014) combine both: each timestamp is a
pair `(l, c)` where `l` tracks the maximum physical time seen and `c` is a counter breaking ties. On a local
or send event with physical clock `pt`: `l' = max(l, pt)`; if `l' == l` then `c += 1` else `c = 0`. On receipt
of `(lm, cm)`: `l' = max(l, lm, pt)`; if `l' == l == lm` then `c = max(c, cm) + 1`; else if `l' == l` then
`c += 1`; else if `l' == lm` then `c = cm + 1`; else `c = 0`. Properties: they respect happens-before like
Lamport clocks, they stay within a bounded distance of wall time (`l - pt` is bounded by the maximum clock
skew in the cluster), and they pack into 64 bits (for example 48 bits of milliseconds and 16 bits of
counter), so they work as sortable, human-readable-ish timestamps. CockroachDB uses HLC timestamps for MVCC
versions. HLC does **not** give you external consistency: two causally unrelated transactions in real time may
be ordered either way, and CockroachDB handles this with an uncertainty interval and read restarts, a
weaker guarantee than Spanner's.

### 6.4 TrueTime and commit wait

Spanner (Corbett et al., OSDI 2012) exposes `TT.now()` returning an interval `[earliest, latest]` guaranteed to
contain absolute time, with uncertainty `epsilon` (half the width). Time masters use GPS receivers and atomic
clocks; each server polls several masters, and between polls the local clock is assumed to drift at the
worst-case rate (200 ppm), so `epsilon` follows a sawtooth that the paper reports in the low
single-digit milliseconds (approximately 1 to 7 ms). Spanner's rule: a read-write transaction picks commit
timestamp `s >= TT.now().latest`, then **waits until `TT.after(s)` is true** before releasing locks and
acknowledging. Expected wait is about `2 * epsilon`. Consequence: if transaction T1 commits before T2 starts
(real time), then `ts(T1) < ts(T2)` (*external consistency*, which equals strict serializability). You buy
global ordering with latency proportional to your clock uncertainty. The takeaway is a design principle:
**uncertainty can be handled by waiting it out, if you can bound it.** Systems without a bound cannot do this
safely; they must use consensus or accept weaker guarantees.

| Mechanism | Detects concurrency | Total order | Size | Needs synced clocks | Real-world use |
|---|---|---|---|---|---|
| Wall clock (LWW) | No | Yes (arbitrary) | 8 B | Yes, for correctness | Cassandra cell timestamps |
| Lamport | No | Yes, with pid tiebreak | 8 B | No | Protocol sequence numbers, Raft terms are Lamport-like |
| Vector / dotted version vector | Yes | Partial | `O(replicas)` | No | Dynamo, Riak |
| HLC | No | Yes | 8-12 B | Loosely (for bounded drift from wall time) | CockroachDB |
| TrueTime | N/A | Yes, external | interval | Yes, specialized hardware | Spanner |

## 7. Quorums and intersection

A **quorum system** is a collection of subsets of nodes such that any two subsets intersect. With `N` replicas,
read quorum `R` and write quorum `W`, if `R + W > N` every read quorum shares at least one node with every
write quorum (pigeonhole), so a read contacting `R` nodes sees at least one replica that took the latest
completed write. Majority quorums (`floor(N/2) + 1`) satisfy it with `R = W` and make any two *writes*
intersect too, which is what prevents two leaders from both committing.

* `N = 3`: majority 2, tolerates 1 failure. `N = 5`: majority 3, tolerates 2. `N = 7`: majority 4, tolerates
  3. Even sizes buy nothing: `N = 4` needs 3 and still tolerates only 1.
* **Availability**: with independent node availability `p`, the cluster is available when at least `m` nodes
  are up: `sum_{k=m}^{N} C(N,k) p^k (1-p)^(N-k)`. For `p = 0.999`, `N = 3` gives about `0.999997`
  (roughly 95 s of unavailability per year); `N = 5` gives about `1 - 1e-8` (well under a second per year).
  The independence assumption is the lie: correlated failures (same rack, same bad deploy, same region) dominate
  in practice, which is why quorums are spread across failure domains and why adding replicas past 5 rarely
  helps.
* **Cost**: a write must reach a majority, so its latency is the *median-fastest* replica's latency (the
  `(f+1)`-th fastest), not the slowest, but a majority spread across regions pays a WAN round trip
  (tens to over 100 ms) on every commit.
* **Flexible Paxos** (Howard, Malkhi, Spiegelman, 2016) observes that only the leader-election quorum and the
  replication quorum must intersect, not each with itself, allowing, for example, a 2-of-5 replication
  quorum with a 4-of-5 election quorum.

**R + W > N is necessary but not sufficient for linearizability.** Counter-example with `N = 3`, `W = 2`,
`R = 2`, no coordination: writer `w` sets `x = 1` and has so far reached only replica A (the write is in flight
and not yet acknowledged). Reader 1 reads A and C, sees `1` (newest by version). Reader 2 starts after reader
1 finished, reads B and C, sees the old value. A read returned `1` and a later read returned `0`: not
linearizable. Fixes: the reader *writes back* the value it saw to a quorum before returning (Attiya, Bar-Noy
and Dolev, "ABD", 1995), or route all operations through a single leader replicated by consensus. Also broken:
**sloppy quorums with hinted handoff** (Dynamo): when preferred replicas are unreachable, writes go to
substitute nodes outside the key's replica set, so `R + W > N` no longer implies intersection of the *real*
replica sets. Concurrent writers with LWW timestamps add a third failure source. These designs are valid; they
simply do not promise linearizability, and you must not describe them as if they did.

## 8. Consensus

**Consensus**: a set of processes each propose a value; they must (agreement) all decide the same value,
(validity) the decided value was proposed by someone, and (termination) every correct process eventually
decides. A **replicated log** is repeated consensus, one instance per log slot. Everything in this section
yields that log, and a log of commands applied by deterministic state machines yields linearizable
replicated services (section 11).

### 8.1 Paxos, for intuition

Lamport's Paxos ("The Part-Time Parliament", written 1989-90, published 1998; the accessible telling is "Paxos
Made Simple", 2001) decides one value (single-decree). Roles: proposers, acceptors, learners. Proposal numbers
`n` are unique and totally ordered.

* **Phase 1 (prepare).** A proposer picks `n` and sends `prepare(n)` to acceptors. An acceptor that has not
  promised a number `>= n` promises to ignore proposals numbered `< n` and replies with the
  highest-numbered proposal it has already accepted, if any.
* **Phase 2 (accept).** If the proposer hears promises from a majority, it sends `accept(n, v)` where `v` is the
  value of the highest-numbered accepted proposal among the promises, or its own value if none. An acceptor
  accepts unless it has promised a higher number. A value is *chosen* once a majority accepted the same
  proposal.

Why it is safe: any two majorities intersect, so a proposer in phase 1 of a later round necessarily hears from at
least one acceptor of any earlier chosen proposal and is forced to re-propose that value. Why it is not
automatically live: two proposers can preempt each other forever (dueling proposers), which FLP says is
unavoidable in general; the fix is a **distinguished proposer** (a leader) chosen by a failure detector.
**Multi-Paxos** runs phase 1 once per leader tenure and then only phase 2 per slot, giving one round trip to a
majority per command in steady state. Real implementations differ widely; "Paxos Made Live" (Chandra, Griesemer,
Redstone, 2007) documents the engineering gap between the paper and Chubby's production implementation.
Viewstamped Replication (Oki and Liskov, 1988; revisited by Liskov and Cowling, 2012) is an equivalent-in-spirit
protocol that predates Paxos's publication.

### 8.2 Raft in detail

Raft (Ongaro and Ousterhout, "In Search of an Understandable Consensus Algorithm", USENIX ATC 2014; Ongaro's
2014 Stanford dissertation is the complete reference) decomposes consensus into leader election, log
replication, and safety, and was designed to be teachable. It is the algorithm behind etcd (and therefore
Kubernetes' control-plane state), Consul, CockroachDB (one Raft group per range), TiKV, and many others.

**State on every server.** Persistent (must be on disk before replying to any RPC): `currentTerm`,
`votedFor`, `log[]` (each entry: term, command). Volatile: `commitIndex`, `lastApplied`. Leader only:
`nextIndex[]`, `matchIndex[]` per follower.

**Terms** are Raft's logical clock: monotonically increasing integers, a new one starting with each election.
Every RPC carries the sender's term. A server that sees a higher term updates `currentTerm` and reverts to
follower; a server receiving a stale term rejects the request. Terms let servers detect obsolete leaders.

```mermaid
stateDiagram-v2
    [*] --> Follower
    Follower --> Candidate: election timeout elapses,<br/>no heartbeat or vote granted
    Candidate --> Candidate: timeout, split vote:<br/>term++ and retry
    Candidate --> Leader: votes from a majority
    Candidate --> Follower: sees AppendEntries from valid leader<br/>or any higher term
    Leader --> Follower: sees a higher term
```

**Leader election.** A follower that hears nothing from a leader for an *election timeout* (randomly chosen per
server, per round, from an interval such as 150-300 ms in the paper) increments `currentTerm`, votes for
itself, persists, and sends `RequestVote(term, candidateId, lastLogIndex, lastLogTerm)` to all. A server grants
its vote if (a) the request's term is `>= currentTerm`, (b) it has not voted in this term for someone else
(`votedFor` is null or equals the candidate), and (c) **the candidate's log is at least as up-to-date as the
voter's**: its last log term is higher, or equal with an index `>=`. Condition (c) is what guarantees a leader
holds every committed entry. A candidate winning votes from a majority becomes leader and immediately sends
heartbeats (empty `AppendEntries`) to assert authority. Because each server votes at most once per term, **at
most one leader per term** (Election Safety). Randomized timeouts make split votes rare and self-healing: with
a spread of `X` ms the chance that two followers time out within one network round-trip of each other is
roughly `rtt / X`.

Timing requirement from the paper: `broadcastTime << electionTimeout << MTBF`. Broadcast time (one RPC round
with disk persistence) is 0.5 to 20 ms depending on storage and network; MTBF of a server is months. For
reference, etcd's defaults are a 100 ms heartbeat interval and a 1000 ms election timeout, chosen for
tolerance of cloud jitter at the cost of slower failover; the etcd docs recommend election timeout at least
10x the round-trip time and heartbeat near the maximum RTT.

**Log replication.** Clients send commands to the leader. The leader appends `(term, command)` to its log, then
issues `AppendEntries(term, leaderId, prevLogIndex, prevLogTerm, entries[], leaderCommit)` to followers. A
follower **rejects** unless its log contains an entry at `prevLogIndex` with term `prevLogTerm`
(consistency check); if an existing entry conflicts with a new one (same index, different term) it deletes that
entry and everything after, then appends. On rejection the leader decrements `nextIndex[follower]` and retries
until the logs match, then streams the rest (an optimization returns the conflicting term and first index so
the leader skips back a whole term at a time). This gives the **Log Matching Property**: if two logs contain an
entry with the same index and term, the logs are identical up to that index. The leader never overwrites or
deletes entries in its own log (**Leader Append-Only**).

**Commit rule.** An entry is committed once the leader has stored it on a majority *and* it is from the
leader's **current term**. The leader advances `commitIndex` to the largest `N` such that a majority have
`matchIndex >= N` and `log[N].term == currentTerm`; earlier-term entries become committed indirectly. The
restriction is not optional. Paper Figure 8 shows the counter-example: S1 is leader in term 2 and replicates
index 2 to S2 only, then crashes; S5 becomes leader in term 3 (votes from S3, S4, S5), appends something else
at index 2 and crashes; S1 returns as leader in term 4 and finishes replicating its term-2 entry to a majority.
If the leader counted that as committed and then crashed, S5 (whose last entry has term 3 > 2, so its log is "more
up-to-date") could win term 5 and overwrite the "committed" entry on S1, S2, S3. Requiring a current-term
entry on a majority forecloses this. A new leader therefore appends a **no-op entry** at the start of its term
so that prior-term entries become committed promptly.

**Safety summary** (the five properties of the paper): Election Safety (one leader per term), Leader
Append-Only, Log Matching, **Leader Completeness** (a committed entry is present in the log of every leader of
all later terms), and State Machine Safety (no two servers apply different commands at the same index).

**Client interaction and linearizable reads.** Writes go through the log. A read served from the leader's state
machine *without* checks is not safe: a deposed leader in a minority partition may not know it was deposed.
Three correct options:

| Read technique | Mechanism | Cost | Assumption |
|---|---|---|---|
| Log read | Put the read in the log | One consensus round and one log entry per read | None beyond Raft's |
| ReadIndex | Leader records current `commitIndex`, confirms it is still leader by a heartbeat round to a majority, waits until `lastApplied >= readIndex`, then serves | One heartbeat round (batchable across many reads) | None beyond Raft's. etcd's linearizable reads work this way |
| Leader lease read | Leader serves locally while its lease (heartbeat acked by majority, plus a bound on clock drift) is valid | No network round trip | **Bounded clock drift**; violated clocks give stale reads |

Follower reads are stale unless they ask the leader for a read index first. For exactly-once *effects* of
retried writes, clients attach `(clientId, sequenceNumber)` and the state machine remembers the last response
per client, returning it on a duplicate (the dissertation's session mechanism).

**Membership changes.** Switching configuration directly is unsafe, since different servers switch at different
moments and two disjoint majorities (one of old, one of new) could each elect a leader. Raft offers two
solutions. **Joint consensus**: the leader replicates a `C_old,new` configuration entry; while it is in effect,
agreement (elections and commits) requires a majority of `C_old` **and** a majority of `C_new` separately; once
`C_old,new` is committed the leader replicates `C_new`. **Single-server changes** (dissertation): add or remove
one server at a time, which is safe because any majority of the old and new configurations must overlap when they
differ by one server. A subtle bug in the single-server approach, reported by Ongaro in 2015 and fixed, requires a
new leader to commit an entry from its own term before accepting a further configuration change. Operational
rule: add a new node as a *non-voting learner* until it has caught up, otherwise a 3-node cluster that adds a 4th
empty node needs 3 of 4 votes with one useless voter and temporarily lowers fault tolerance.

**Log compaction.** An unbounded log is unaffordable. Each server independently takes a **snapshot** of the
state machine, records `lastIncludedIndex` and `lastIncludedTerm`, and discards the log up to there. A leader
that must send entries a follower needs but has already compacted sends `InstallSnapshot` in chunks. Snapshots
must be taken concurrently with serving (copy-on-write or fork), as snapshot time is proportional to state
size.

**Pre-vote and CheckQuorum.** A server partitioned from the cluster times out repeatedly, inflating its term
(say, to 57). When it rejoins, its high-term messages force the healthy leader to step down: a needless
election. The **Pre-Vote** phase (dissertation) has a candidate first ask whether it *would* win
without incrementing its term; a node that still hears from a live leader refuses. **CheckQuorum** makes a
leader step down if it has not heard from a majority within an election timeout, so a partitioned leader stops
claiming leadership, and (with leases) stops serving reads. etcd implements both.

**Performance model.** A commit costs one `fsync` on the leader and on a majority of followers (in parallel with
sending) plus one round trip to the `(f+1)`-th fastest follower. With NVMe `fsync` in 0.05-1 ms (approximate;
device and write-cache dependent, measure with `fio --fsync=1` or `pg_test_fsync`), cross-AZ RTT roughly
0.5-2 ms, a commit is 1-4 ms; with a cloud network disk with 2-10 ms `fsync` it is dominated by disk; across
regions it is dominated by RTT (50-150 ms). Throughput comes from **batching** many log entries per
`AppendEntries` and per `fsync` (group commit), and from pipelining RPCs without waiting for acks. A single
Raft group is bounded by one leader's CPU, disk and NIC, so large systems run thousands of groups (multi-Raft,
as in CockroachDB and TiKV).

| Property | Paxos (Multi-Paxos) | Raft | Zab (ZooKeeper) | Viewstamped Replication |
|---|---|---|---|---|
| Leader | Optional / emergent | Strong, required | Strong | Strong (primary) |
| Log holes allowed | Yes (slots decided independently) | No (contiguous log) | No (ordered broadcast) | No |
| Specification | Many variants, underspecified for production | One complete spec incl. membership, snapshots | Described in papers | Described in papers |
| Typical users | Chubby, Spanner (per-group Paxos), Megastore | etcd, Consul, CockroachDB, TiKV | ZooKeeper | Teaching, some research systems |

## 9. Leader election, leases, and fencing tokens

### 9.1 Why a leader

A single leader serializes decisions (cheap) but creates the question "who is the leader *right now*, and how
does everyone, including the old leader, find out?" Consensus-based election (Raft) answers it with terms. Many
systems instead use an external coordination service and a **lease**.

A **lease** (Gray and Cheriton, 1989) is a time-bounded grant: the lock service says "you are leader until
`T`", and the holder renews before expiry. If the holder dies or is partitioned, the grant lapses and someone else
can take it without a failure detector's guess about the holder's liveness. Leases trade *liveness after
failure* (you wait up to a TTL) for not needing the holder's cooperation. Typical TTL: 5-30 s.

### 9.2 The classic lease-expiry bug

```mermaid
sequenceDiagram
    participant C1 as Client 1
    participant L as Lock service
    participant C2 as Client 2
    participant S as Storage
    C1->>L: acquire (TTL 10 s)
    L-->>C1: granted, lease valid until t=10
    Note over C1: checks lease valid (t=1), then<br/>stop-the-world pause begins
    Note over L: t=10 lease expires
    C2->>L: acquire
    L-->>C2: granted (token 34)
    C2->>S: write(x, B, token 34)
    S-->>C2: ok
    Note over C1: t=25 process resumes,<br/>still believes it holds the lock
    C1->>S: write(x, A)  (no token or token 33)
    S-->>C1: ok (WITHOUT FENCING)
    Note over S: A overwrote B: both clients<br/>were "leader"
```

The ordering of "check the lease" and "do the write" cannot be made atomic from the client's side, no matter
how late you check. Between *any* check and the following I/O there is an unbounded window (pause, descheduling,
packet delay in the network, a write sitting in a kernel buffer). Shortening the window shrinks the probability,
not to zero. Variants of the same bug: clock jumps forward on the *client* so it thinks the lease is still valid
when it is not (it measured expiry with wall time that was stepped back); lock service clock jumps forward
so the lease expires early; a delayed packet carries a write that is delivered after the lease was handed off.

Mitigations in order of strength:

1. **Fencing tokens** (below): make the *resource* reject stale holders. Correct under arbitrary pauses and clock
   errors.
2. Holder-side conservatism: measure expiry with the monotonic clock from just *before* sending the request;
   treat the lease as expiring at `t_send + TTL*(1 - drift_bound) - safety_margin`; stop work earlier than the
   server would expire it. Reduces, does not eliminate, the problem.
3. Self-fencing by process death: on missing a renewal, kill the process (STONITH, "shoot the other node in the
   head" in HA clusters). Works if the kill is reliable and faster than the harm.

### 9.3 Fencing tokens

The lock service returns a **monotonically increasing integer** with every grant (the Chubby paper calls the
mechanism a *sequencer*; ZooKeeper's `zxid` or a sequential znode number, and etcd's key revision, are natural
sources; in Postgres, a `bigserial` or a counter updated in the same transaction as the lease row). Every
write the leader makes to the protected resource carries the token. The resource tracks the highest token it has
seen and **rejects any request with a lower one**. Now the stale client's write in the diagram is refused,
regardless of how long it paused or what its clock says. The requirement that falls on you: *the resource must
participate*. Options when the resource is a database: put the token in a column and make writes conditional
(`UPDATE t SET ... , fence = $tok WHERE id = $id AND fence <= $tok`, and check rows affected); for object
stores, use conditional writes (ETag / generation preconditions). If the resource cannot check, no lock design
can make it safe, and you should redesign so that it can (a single writer per partition enforced by the
partition's own consensus group is the standard answer). The Rust sketch in section 17.4 shows the check.

**Leases without fencing** are acceptable only for *efficiency* locks, where occasionally running a job twice is
a cost, not a corruption (for example "avoid two workers computing the same expensive report"). The question to
ask: *if two holders act simultaneously, is the result wrong or merely wasteful?*

## 10. Distributed locks and the Redlock controversy

A lock built on a single Redis instance (`SET key token NX PX ttl`, release by compare-and-delete in a Lua
script) is simple and fast but has two problems: the instance is a single point of failure, and with
asynchronous replication a failover can lose the key (the replica promoted did not receive it), so two
clients hold the lock.

**Redlock** (antirez, Redis documentation) addresses availability with `N = 5` independent Redis masters
(no replication among them). The client: records the start time; tries to `SET` the same key with a random
value and TTL on all `N` sequentially with a small per-node timeout; counts successes; considers the lock
acquired if it got a majority (3) **and** total elapsed time is less than the TTL; validity time is
`TTL - elapsed - clock_drift_allowance`; on failure, releases everywhere.

Martin Kleppmann's 2016 critique ("How to do distributed locking") and Salvatore Sanfilippo's reply ("Is
Redlock safe?") are worth reading in full. State of the arguments, fairly:

| Question | Kleppmann's position | Sanfilippo's position |
|---|---|---|
| Is there a safe use? | Redlock is too heavy for efficiency locks (a single instance suffices) and not safe enough for correctness locks | It is designed for people who need stronger guarantees than a single node, with explicit assumptions |
| Process pauses | A pause between acquisition and use can outlive the lease, and nothing fences the stale client | Redlock checks elapsed time after acquisition; a pause *after* that check is a problem for every lock system, including ones with a fencing-token scheme, because the check on the resource is a different step |
| Fencing tokens | Redlock produces random values, not monotonic numbers, so it cannot support fencing; a counter needs consensus | A random token plus a compare-and-set at the resource gives equivalent protection when the resource supports it |
| Clocks | The algorithm depends on bounded clock drift and no big jumps; a Redis node whose clock jumps forward can expire a key early so two clients both reach a majority | It needs only that clocks advance at roughly the same *rate* (relative time), not synchronized wall time; implementations should use a monotonic clock |
| Timing assumptions | Safety should not depend on bounded delay and drift (the synchronous-model assumptions of section 4) | Practical systems already assume bounded drift over a TTL; the failure window is small |

The principled summary (Kleppmann's standard, and one most staff engineers would accept): **if correctness
matters, do not depend on timing for safety.** Use a coordination service with consensus (ZooKeeper, etcd,
Consul) *and* fence at the resource; if the resource cannot be fenced, assume the lock is a performance hint.
Redlock's safety depends on timing assumptions that are false in precisely the incidents you care about,
which is why many engineers avoid it for correctness-critical use. It is still reasonable for efficiency use
if you want redundancy beyond one node. Whichever stance you take, be able to state the assumptions.

Related primitives you will meet: ZooKeeper ephemeral and sequential znodes (lock recipe: create sequential
child, hold the lock if lowest, watch only the predecessor to avoid thundering herd); etcd leases and
transactions (`If(createRevision == 0).Then(put with lease)`), `concurrency.Mutex`; Postgres advisory locks
(per-session, vanish with the connection, tied to a single database node); Kubernetes Lease objects for
controller leader election (the holder renews a timestamp; fencing is up to the controller and a known
weakness, which is why controllers must be idempotent).

## 11. Replicated state machines and linearizability

### 11.1 The RSM recipe

If a service is a **deterministic** state machine (same sequence of commands yields the same state and
responses), then replicating the *log of commands* with consensus and applying in order on every replica gives
fault-tolerant replicas that stay identical (Schneider, "Implementing Fault-Tolerant Services Using the State
Machine Approach", 1990). Determinism is the catch: commands must not read the local clock, a random number
generator, or iterate a hash map in an unspecified order; the leader resolves nondeterminism *before*
replicating (for example, it stamps `now()` into the command). Violations show up as replica divergence that
no consensus protocol can notice, because consensus only agrees on the *inputs*.

### 11.2 Linearizability

Herlihy and Wing (1990): a history of operations (each with an invocation time and a response time) is
**linearizable** if each operation can be assigned a single *linearization point* between its invocation and
its response, such that the resulting sequential order is valid for the object's sequential specification
(a register returns the latest written value) and consistent with real-time order (if op A responded before op
B was invoked, A precedes B). Informally: the system behaves as if there were one copy of the data and every
operation took effect atomically at some instant within its duration. Properties worth remembering:

* It is **composable (local)**: a history over several objects is linearizable iff each object's sub-history is.
  This is what lets you check per key.
* It is stronger than serializability (which orders *transactions* but not necessarily in real time) and
  strict serializability is "serializable + linearizable".
* It does not mean read-your-writes only; it forbids *any* new/old inversion across clients.

### 11.3 Checking a recorded history

Given a history of operations with `(client, invoke_time, return_time, op, args, result)`, deciding
linearizability is NP-complete in general (Gibbons and Korach, 1997), but a search with memoization is fast
enough for the histories tests produce (thousands of operations, with per-key partitioning). The
Wing-Gong algorithm and Gavin Lowe's refinement ("Testing for Linearizability", 2017) in outline:

1. Sort events into a timeline of invocation and response events. An operation is **minimal** (a candidate to
   linearize next) if no other not-yet-linearized operation *responded before it was invoked*.
2. Depth-first: pick a minimal operation `o`; apply it to the sequential model; if the model's result equals
   `o`'s observed result, mark `o` linearized and recurse; otherwise backtrack and try another candidate.
3. If all operations are linearized: **linearizable**. If the search exhausts every candidate: **not
   linearizable** and the longest prefix found is your counterexample.
4. **Memoize** on `(set of linearized operations, model state)`; the same pair reached by different orders
   need not be explored twice (this is Lowe's contribution and turns many exponential cases tractable).
5. Treat **indeterminate** operations (client timed out; the request may or may not have been applied) as
   having a response time of `infinity`: they may take effect at any point after invocation, or never. Dropping
   them or treating timeouts as failures produces false positives (reports of bugs that are not bugs) *and*
   false negatives.

Tools that implement this: Knossos (Jepsen's checker, Clojure), Porcupine (Go, by Anish Athalye), and Elle for
transactional isolation anomalies. Your project builds a simple version in a language of your choice. Typical
model for a register: state is the current value; `write(v)` sets it and returns ok; `read` must return the
current state.

## 12. Failure detectors, gossip, and membership

### 12.1 Failure detectors

A detector's quality has two axes: **completeness** (every crashed node is eventually suspected) and
**accuracy** (healthy nodes are not suspected). In an asynchronous system you can have the first perfectly and
the second only eventually. The design knob is the timeout: short means fast detection but false positives
(spurious elections, needless rebalancing); long means slow failover.

**Phi accrual** (Hayashibara, Defago, Yared, Katayama, 2004) outputs a continuous *suspicion level* rather
than a binary verdict. It keeps a sliding window of heartbeat inter-arrival times and computes
`phi(t) = -log10( P(next heartbeat arrives later than t since the last one) )`. `phi = 1` means a roughly 10%
chance the node is alive and merely late; `phi = 8` roughly `1e-8`. The application picks a threshold
(Cassandra's `phi_convict_threshold` defaults to 8, and Akka's failure detector uses the same idea) and the
detector *adapts* to the observed jitter: a link with high variance yields a larger tolerance automatically.
Using the exponential model Cassandra uses, `phi = elapsed / (mean * ln 10)`, which the sketch in 17.5
implements: with a 1 s mean, 18.4 s of silence gives `phi = 8`. Real network jitter is not exponential;
treat the formula as a heuristic and *measure* false-positive rate against your own heartbeat traces (lab 7).

### 12.2 Gossip dissemination

In a **gossip** (epidemic) protocol each node periodically picks `k` random peers and exchanges state
(Demers et al., "Epidemic Algorithms for Replicated Database Maintenance", 1987). Properties: no
coordinator, per-node load constant regardless of `N`, robust to node loss, and information reaches all `N`
nodes in `O(log N)` rounds with high probability. For push gossip with fan-out 1, Pittel's result gives
about `log2(N) + ln(N)` rounds: for `N = 1,000,000`, roughly `20 + 13.8 = 34` rounds. With a 1-second gossip
interval, a cluster-wide update takes on the order of half a minute; use a larger fan-out or shorter interval for
faster spread (fan-out `k` cuts the base of the logarithm to about `k+1`). Cost: each round sends `N*k` messages
cluster-wide, so *bytes per message* and the *convergence delay* are your two dials. Anti-entropy
(push-pull of state digests, Merkle trees) repairs what rumor-mongering leaves behind. Weaknesses: eventual
rather than bounded convergence; stale membership view windows; message amplification during churn; and
susceptibility to malicious or buggy nodes injecting state.

### 12.3 Membership with SWIM

SWIM (Das, Gupta, Motivala, 2002) separates failure detection from dissemination. Each protocol period a node
pings one random member; if no ack in time, it asks `k` other members to ping the target indirectly (this is
the key trick: it distinguishes "target is dead" from "my link to the target is bad", reducing false
positives caused by a single bad path); if still no ack the target is marked **suspect**, and only after a
suspicion timeout declared dead (the suspicion window lets the target refute with an incarnation number).
Updates piggyback on ping messages. HashiCorp's Serf and `memberlist` library (used by Consul for LAN gossip)
implement SWIM with extensions, and Cassandra and Riak use gossip-based membership and ring state. Contrast with
consensus-managed membership (etcd, ZooKeeper): gossip scales to thousands of nodes and tolerates anything but is
only eventually consistent; consensus gives a single authoritative view but is capped at a handful of voters and
stops under quorum loss. Common architecture: a small consensus core for authoritative metadata plus gossip for
data-plane membership and health.

| Mechanism | Convergence | Failure semantics | Scales to | Choose when |
|---|---|---|---|---|
| Heartbeats to a central monitor | Fast (1-3 timeouts) | Monitor is a SPOF | Hundreds | Small clusters, monitor is itself replicated |
| All-to-all heartbeat | Fast | `O(N^2)` messages | Tens | Small consensus groups |
| Gossip + phi accrual | `O(log N)` rounds | Adaptive suspicion, eventual | 1,000s+ | Large, leaderless, AP clusters |
| SWIM | `O(log N)` | Indirect probes cut false positives | 1,000s+ | Membership and health for large fleets |
| Consensus-managed membership | One commit | Linearizable view | 3-7 voters | Authoritative cluster config |

## 13. CRDTs, idempotence, and commutativity

If you cannot or do not want to coordinate, make the *data type* tolerate disorder. A **state-based CRDT**
(convergent replicated data type; Shapiro, Preguica, Baquero and Zawirski, 2011) has a merge function that is a
**join** on a semilattice: **commutative** (`a.merge(b) == b.merge(a)`), **associative**, and **idempotent**
(`a.merge(a) == a`). Then any replicas that eventually receive each other's states, in any order, with any
duplication, converge to the same value (**strong eventual consistency**). **Operation-based** CRDTs instead
broadcast operations that must commute, and require reliable causal delivery with no duplicates.

| Type | State | Merge | Notes |
|---|---|---|---|
| G-counter | map `replica -> count` | pointwise `max` | Value is the sum. Increment only |
| PN-counter | two G-counters `(P, N)` | merge both | Value `sum(P) - sum(N)`. Cannot enforce a lower bound (inventory cannot go below zero without coordination) |
| LWW-register | `(value, timestamp)` | higher timestamp wins; tie-break by replica id | Simple; silently drops concurrent writes; depends on clock quality |
| MV-register | set of `(value, version vector)` | keep concurrent maxima | Surfaces conflicts to the app (Dynamo siblings) |
| G-set | set | union | Add only |
| 2P-set | `(added, removed)` | union both | An element once removed can never be re-added |
| OR-set (add-wins) | set of `(element, unique tag)` plus tombstones of removed tags | union | `remove` deletes only the tags it has *observed*; a concurrent `add` survives. Tombstones grow without compaction; garbage collection needs causal-stability knowledge |

The OR-set's semantics is a design decision, not an accident: with add-wins, concurrent `add(x)` and
`remove(x)` leave `x` present. Remove-wins variants exist. A shopping cart with add-wins may resurrect a
deleted item; that is a product choice you must make deliberately. Real deployments: Riak data types
(counters, sets, maps, registers), Redis Enterprise active-active (CRDB), collaborative editors (sequence
CRDTs such as RGA and Logoot; Yjs and Automerge libraries), and Akka Distributed Data. CRDT limits: they
express only *monotonic* invariants. "Balance never below zero", "username unique", "at most one leader"
require coordination, which is exactly the content of the CALM theorem (Hellerstein and Alvaro, "Keeping
CALM", CACM 2020): a program has a consistent, coordination-free implementation if and only if it is monotonic.

### Idempotence and commutativity as design tools

* **Idempotent** operation: `f(f(x)) = f(x)` in effect. `SET balance = 50` is; `balance += 10` is not.
  Retries are safe only for idempotent operations, so convert: attach a unique request id and record it with the
  effect in the same transaction (`INSERT ... ON CONFLICT DO NOTHING`), or use a conditional write
  (compare-and-set on a version).
* **Commutative** operations need no ordering. Combined with associativity and idempotence this is "ACID 2.0"
  in Helland and Campbell's "Building on Quicksand" (CIDR 2009): the properties that let you apply messages in
  any order, any number of times, and reconcile later.
* Practical test: **replay the same message stream twice and shuffle it**; if the final state differs, the
  handler is neither idempotent nor commutative (lab 5 does this).

## 14. Distributed transactions

An atomic transaction across several nodes must commit everywhere or nowhere.

### 14.1 Two-phase commit (2PC)

A coordinator asks every participant to **prepare**. A participant that votes yes has *durably logged* its
ability to commit and now **cannot unilaterally abort**: it holds locks and waits. If all vote yes the
coordinator durably logs the decision (the **commit point**) and tells everyone to commit; any no, or a
timeout, means abort.

```mermaid
sequenceDiagram
    participant C as Coordinator
    participant A as Participant A
    participant B as Participant B
    C->>A: prepare
    C->>B: prepare
    A-->>C: vote yes (prepared, locks held, logged)
    B-->>C: vote yes (prepared, locks held, logged)
    Note over C: log COMMIT durably (commit point)
    C->>A: commit
    C->>B: commit
    A-->>C: ack
    B-->>C: ack
    Note over A,B: If C crashes after the votes and before the decision<br/>is delivered, A and B are IN DOUBT and block, holding locks
```

**The blocking problem.** If the coordinator crashes after participants have voted yes, they cannot decide
alone: committing is wrong if someone else voted no, aborting is wrong if the coordinator already told another
participant to commit. They hold row locks until the coordinator returns. In PostgreSQL an orphaned
`PREPARED TRANSACTION` holds its locks and prevents vacuum from removing dead rows past its snapshot until
someone runs `COMMIT PREPARED` or `ROLLBACK PREPARED`; monitor `pg_prepared_xacts`. Message cost is `4N`
messages and two forced log writes per participant. 2PC is atomic-commit, not consensus.

**3PC** (Skeen, 1981) adds a pre-commit phase so participants can progress after a coordinator crash, but it
assumes a synchronous network with reliable failure detection; under a partition it can violate atomicity,
so it is not used in practice. The modern fix is to make the *coordinator's state itself fault-tolerant*: Gray and
Lamport's Paxos Commit (2006), and Spanner, where each participant and the coordinator are Paxos groups, so
the "coordinator crash" is a leader failover rather than an outage.

### 14.2 Percolator and Spanner

**Percolator** (Peng and Dabek, OSDI 2010) layers snapshot-isolation transactions on Bigtable, which offers
only single-row atomicity, using a central **timestamp oracle** for start and commit timestamps. Each cell has
`data`, `lock` and `write` columns. Commit: (1) *prewrite* every cell, writing data and a lock; one cell is chosen
the **primary** and the other locks point to it; if any cell has a conflicting lock or a newer write, abort;
(2) commit the primary by writing a `write` record and removing its lock in one single-row atomic operation;
this is the commit point; (3) asynchronously commit the secondaries. A client that crashes midway leaves
locks; any other transaction that encounters a stale lock inspects the primary: if the primary's lock is gone
and a write record exists, **roll forward** the secondary; if the primary lock is still there past a timeout,
**roll back**. The decision lives in one row, so recovery needs no coordinator. TiDB's transaction model is
Percolator-derived.

**Spanner** runs 2PC across Paxos groups with locking for read-write transactions and uses TrueTime
timestamps (section 6.4) to give external consistency and lock-free snapshot reads at a chosen timestamp.

| Approach | Atomicity | Isolation | Blocking on coordinator loss | Latency | Use when |
|---|---|---|---|---|---|
| 2PC (classic XA) | Yes | Per participant locks | Yes (in doubt) | 2 round trips, 2 forced writes | Few resource managers, short transactions, same datacenter |
| 2PC over consensus groups (Spanner, CockroachDB) | Yes | Serializable / strict serializable | Failover of the group leader | 2PC + consensus per participant | Geo-distributed SQL, large scale |
| Percolator | Yes | Snapshot isolation | Locks cleaned lazily by readers | Several RPCs + oracle | Layering transactions on a KV store |
| Deterministic ordering (Calvin, Thomson et al. 2012) | Yes | Serializable | No 2PC; a sequencing layer orders transactions first | One consensus round for batch, then local execution | Predictable-footprint transactions |
| Saga (Garcia-Molina and Salem, 1987) | Eventually, via compensation | None across steps (intermediate states visible) | N/A (steps are local) | Sum of steps | Long-running business processes (module 08) |

A decision rule: first try to avoid the distributed transaction by keeping the data that must change together on one
shard (module 05); next use a saga or outbox with idempotent steps and accept visible intermediate states; use
distributed ACID only where the invariant truly spans partitions and the business cannot tolerate compensation.

## 15. Exactly-once myths, the end-to-end argument, and backpressure

### 15.1 Exactly-once delivery does not exist; exactly-once effect does

Two Generals plus the timeout ambiguity of section 3.3 mean a sender can never know whether the receiver
processed a message it did not get an ack for. The menu:

| Semantics | Mechanism | Failure behaviour |
|---|---|---|
| At-most-once | Send, never retry | Lost on failure |
| At-least-once | Retry until acked | Duplicates on failure |
| Exactly-once *effect* | At-least-once + idempotent receiver (dedup by id, conditional write, transactional offset commit) | Duplicates delivered, effects applied once |

Where vendors say "exactly-once" they mean the third row inside a defined boundary. Kafka's idempotent producer
(producer id and per-partition sequence numbers) and transactions provide exactly-once semantics for the
read-process-write cycle *within Kafka*, as atomic output plus offset commit; an external side effect (an HTTP
call, an email) inside your processor is outside that boundary and still needs its own idempotency key. Design
rule: every retry must carry a stable identifier; every non-idempotent effect is recorded with that identifier in
the same atomic step that makes it durable. For payments, send an idempotency key chosen by the client and
persisted before the first attempt, and make the server return the original response on repeats (module 08
covers the outbox and inbox patterns).

### 15.2 The end-to-end argument

Saltzer, Reed and Clark (1984): a function (reliability, ordering, deduplication, encryption) can be completely
and correctly implemented only with the knowledge of the application at the endpoints; implementing it in lower
layers is at best a performance optimization. TCP's checksum and acks do not prevent a duplicate `POST` when the
client's connection drops after the server committed; only an application-level idempotency check does.
Implications: do not hold a hop-by-hop reliable queue as proof that the end-to-end effect is exactly-once;
checksum data you store (disks and networks both flip bits; `sdm util checksum` in labs); add application ids
and acks at the layer that has the knowledge.

### 15.3 Backpressure and flow control

A coordination protocol also needs to survive *overload*. If the consumer is slower than the producer and the
buffer is unbounded, latency grows without bound (Little's law, `L = lambda * W`, module 02) until memory runs out;
a bounded buffer forces a choice. The options for a bounded queue, in order of preference when the producer is
under your control:

1. **Propagate backpressure**: block or slow the producer (bounded channel `send` blocks; TCP receive windows; HTTP/2
   stream windows; Kafka consumer `pause`; credit-based flow control where the receiver grants `n` credits).
2. **Shed load**: reject early with a clear signal (HTTP 429/503 with `Retry-After`, gRPC `RESOURCE_EXHAUSTED`)
   rather than accept work you will time out on.
3. **Drop with policy**: drop oldest (telemetry) or newest (user requests whose clients will retry).
4. **Buffer**: only up to a bound that equals the latency you are willing to add.

For consensus groups specifically: bound the number of in-flight proposals and the apply queue; a Raft leader
that accepts writes faster than followers can fsync accumulates an ever-growing uncommitted tail and eventually
stalls or runs out of memory (etcd returns a "etcdserver: too many requests" error when the
proposal queue is saturated). Retries are amplifiers: unbounded retries during overload create a retry storm
(module 10); retry with jittered exponential backoff, a retry budget, and deadlines propagated across hops.

## 16. Testing distributed systems

You cannot reason your way to correctness; the bugs live in interleavings that happen once per billion
operations. Three practices, in increasing rigor:

1. **Fault injection under load (Jepsen-style).** Kyle Kingsbury's Jepsen runs clients that issue operations while
   a *nemesis* injects partitions, process kills and pauses (`SIGSTOP`/`SIGCONT`), and clock skew, records every
   operation's invocation and outcome as a **history**, and runs a **checker** (linearizability, snapshot
   isolation, and so on) over the history. Jepsen analyses have documented violations in many widely deployed
   databases and coordination services. Your project follows the same architecture: *generator* (workload),
   *client* (records history, with indeterminate results for timeouts), *nemesis* (here `sdm proxy` partitions
   and process kills), *checker* (section 11.3).
2. **Deterministic simulation.** Run the whole cluster in one thread with simulated network, disk and clock,
   driven by a seeded PRNG that decides message delays, drops, crashes and reorderings; any failure reproduces
   exactly from its seed, and you can run millions of simulated hours overnight. FoundationDB's team built the
   database around this and credits it for its reliability; TigerBeetle's simulator is a more recent example.
   `sdm sim raft --seed S` is this idea in miniature: same seed, same trace, every time. Design for it
   from day one: inject the clock, the network and the randomness as interfaces (the Rust sketch below takes time
   as an argument and uses a seeded generator for exactly this reason).
3. **Model checking and proofs.** TLA+ (Lamport) specs of Raft and Paxos are public; AWS has written about using
   TLA+ on S3, DynamoDB and others ("How Amazon Web Services Uses Formal Methods", Newcombe et al., CACM 2015).
   Worthwhile for the core protocol, not for the entire system.

What to check: linearizability of single-key operations; *no acknowledged write lost* after the cluster heals;
*at most one leader per term*; eventual convergence for CRDTs after healing. What to inject: symmetric and
asymmetric partitions (A reaches B but B cannot reach A), a leader-only partition, a one-way slow link,
process pauses longer than the lease or election timeout, crash during `fsync`, restart with a stale disk,
clock steps of both signs. And run for long enough that the *rare* interleaving appears: hundreds of thousands
of operations per run, tens of runs per fault schedule.

## 17. Rust examples

All snippets are `std`-only, edition 2024, and were compiled and run with `rustc --edition 2024`. They are
mechanism sketches, not production code.

### 17.1 Lamport and vector clocks

```rust
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Lamport clock: a single counter.
#[derive(Default, Debug)]
struct Lamport(u64);

impl Lamport {
    fn tick(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }
    fn on_receive(&mut self, msg_ts: u64) -> u64 {
        self.0 = self.0.max(msg_ts) + 1;
        self.0
    }
}

/// Vector clock keyed by node id.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
struct VClock(BTreeMap<&'static str, u64>);

impl VClock {
    fn tick(&mut self, node: &'static str) {
        *self.0.entry(node).or_insert(0) += 1;
    }
    fn merge(&mut self, other: &VClock) {
        for (&k, &v) in &other.0 {
            let e = self.0.entry(k).or_insert(0);
            *e = (*e).max(v);
        }
    }
    /// Some(Less) = self happened-before other; None = concurrent.
    fn compare(&self, other: &VClock) -> Option<Ordering> {
        let (mut le, mut ge) = (true, true);
        for k in self.0.keys().chain(other.0.keys()) {
            let a = self.0.get(k).copied().unwrap_or(0);
            let b = other.0.get(k).copied().unwrap_or(0);
            if a > b { le = false; }
            if a < b { ge = false; }
        }
        match (le, ge) {
            (true, true) => Some(Ordering::Equal),
            (true, false) => Some(Ordering::Less),
            (false, true) => Some(Ordering::Greater),
            (false, false) => None,
        }
    }
}

fn main() {
    let (mut a, mut b) = (Lamport::default(), Lamport::default());
    let t = a.tick();
    assert_eq!(b.on_receive(t), 2);
    // Lamport: e -> f implies L(e) < L(f), but not the converse.
    let (_x, y) = (a.tick(), b.tick());
    assert!(y > 0);

    let mut va = VClock::default();
    let mut vb = VClock::default();
    va.tick("a"); // a1
    vb.tick("b"); // b1, concurrent with a1
    assert_eq!(va.compare(&vb), None);
    let mut vc = va.clone();
    vc.merge(&vb);
    vc.tick("c");
    assert_eq!(va.compare(&vc), Some(Ordering::Less));
    println!("ok");
}
```

The `compare` function is the whole story of vector clocks: both `le` and `ge` false means concurrent, which is
the case Lamport clocks cannot represent.

### 17.2 CRDTs: G-counter, PN-counter, OR-set

```rust
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default, Debug, PartialEq)]
struct GCounter(BTreeMap<u32, u64>); // replica id -> increments by that replica

impl GCounter {
    fn inc(&mut self, replica: u32, n: u64) {
        *self.0.entry(replica).or_insert(0) += n;
    }
    fn value(&self) -> u64 {
        self.0.values().sum()
    }
    /// Join: pointwise max. Commutative, associative, idempotent.
    fn merge(&mut self, other: &Self) {
        for (&r, &v) in &other.0 {
            let e = self.0.entry(r).or_insert(0);
            *e = (*e).max(v);
        }
    }
}

/// PN-counter = two G-counters.
#[derive(Clone, Default, Debug)]
struct PNCounter { p: GCounter, n: GCounter }
impl PNCounter {
    fn add(&mut self, r: u32, d: i64) {
        if d >= 0 { self.p.inc(r, d as u64) } else { self.n.inc(r, d.unsigned_abs()) }
    }
    fn value(&self) -> i64 { self.p.value() as i64 - self.n.value() as i64 }
    fn merge(&mut self, o: &Self) { self.p.merge(&o.p); self.n.merge(&o.n); }
}

type Tag = (u32, u64); // (replica, per-replica sequence number): globally unique

/// Observed-remove set (add-wins). Each add creates a unique tag;
/// remove tombstones only the tags it has observed.
#[derive(Clone, Default, Debug)]
struct OrSet {
    adds: BTreeSet<(String, Tag)>,
    removed: BTreeSet<Tag>,
    seq: u64,
}

impl OrSet {
    fn add(&mut self, replica: u32, elem: &str) {
        self.seq += 1;
        self.adds.insert((elem.to_string(), (replica, self.seq)));
    }
    fn remove(&mut self, elem: &str) {
        for (e, tag) in &self.adds {
            if e == elem {
                self.removed.insert(*tag);
            }
        }
    }
    fn contains(&self, elem: &str) -> bool {
        self.adds.iter().any(|(e, t)| e == elem && !self.removed.contains(t))
    }
    fn merge(&mut self, o: &Self) {
        self.adds.extend(o.adds.iter().cloned());
        self.removed.extend(o.removed.iter().copied());
    }
}

fn main() {
    let (mut a, mut b) = (GCounter::default(), GCounter::default());
    a.inc(1, 3);
    b.inc(2, 4);
    let (mut ab, mut ba) = (a.clone(), b.clone());
    ab.merge(&b);
    ba.merge(&a);
    ba.merge(&a); // idempotent
    assert_eq!(ab, ba);
    assert_eq!(ab.value(), 7);

    let mut pn = PNCounter::default();
    pn.add(1, 5);
    pn.add(1, -2);
    assert_eq!(pn.value(), 3);

    // Add-wins: concurrent add(x) at r2 and remove(x) at r1 -> x survives.
    let mut r1 = OrSet::default();
    r1.add(1, "x");
    let mut r2 = r1.clone();
    r1.remove("x");
    r2.seq = 100; // distinct tag space for the sketch
    r2.add(2, "x");
    let mut m = r1.clone();
    m.merge(&r2);
    assert!(m.contains("x"));
    println!("ok");
}
```

Note the OR-set test: the remove only tombstones tags it *observed* at the time, so the concurrently added tag
survives the merge. The `seq` assignment in `main` just keeps the sketch's tags unique; a real implementation
derives the tag from `(replica_id, local_counter)` with the counter persisted.

### 17.3 Raft election timer and term logic

This sketch has no log and no network: a lock-step harness delivers messages instantly. Notice that time enters
only through `tick(dt)`, and the randomness is seeded, so runs are deterministic (the property that makes
simulation testing possible). The omitted log up-to-date check is noted in the comment; the real vote rule needs it.

```rust
/// Deterministic sketch of Raft's election logic (no log, no network).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role { Follower, Candidate, Leader }

#[derive(Debug, PartialEq)]
enum Out {
    RequestVote { term: u64 },
    Heartbeat { term: u64 },
}

struct Xorshift(u64);
impl Xorshift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        self.0 = x;
        x
    }
}

struct Node {
    id: u32,
    cluster: usize,
    role: Role,
    term: u64,
    voted_for: Option<u32>, // must be persisted before replying in a real system
    votes: usize,
    elapsed_ms: u64,
    timeout_ms: u64,
    rng: Xorshift,
}

const ELECTION_MIN: u64 = 150;
const ELECTION_SPAN: u64 = 150; // timeout in [150, 300)
const HEARTBEAT_MS: u64 = 50;

impl Node {
    fn new(id: u32, cluster: usize) -> Self {
        let mut rng = Xorshift(0x9E37_79B9_7F4A_7C15 ^ ((id as u64 + 1) * 0x1000_0001));
        let timeout_ms = ELECTION_MIN + rng.next() % ELECTION_SPAN;
        Node { id, cluster, role: Role::Follower, term: 0, voted_for: None,
               votes: 0, elapsed_ms: 0, timeout_ms, rng }
    }
    fn reset_timer(&mut self) {
        self.elapsed_ms = 0;
        self.timeout_ms = ELECTION_MIN + self.rng.next() % ELECTION_SPAN; // re-randomize
    }
    fn majority(&self) -> usize { self.cluster / 2 + 1 }

    /// Advance the clock by dt ms; may emit messages.
    fn tick(&mut self, dt: u64) -> Option<Out> {
        self.elapsed_ms += dt;
        match self.role {
            Role::Leader if self.elapsed_ms >= HEARTBEAT_MS => {
                self.elapsed_ms = 0;
                Some(Out::Heartbeat { term: self.term })
            }
            Role::Follower | Role::Candidate if self.elapsed_ms >= self.timeout_ms => {
                self.role = Role::Candidate;
                self.term += 1;
                self.voted_for = Some(self.id);
                self.votes = 1;
                self.reset_timer();
                Some(Out::RequestVote { term: self.term })
            }
            _ => None,
        }
    }

    /// Any message carrying a higher term demotes us.
    fn observe_term(&mut self, t: u64) {
        if t > self.term {
            self.term = t;
            self.role = Role::Follower;
            self.voted_for = None;
        }
    }

    fn on_heartbeat(&mut self, term: u64) {
        self.observe_term(term);
        if term == self.term {
            self.role = Role::Follower;
            self.reset_timer();
        }
    }

    /// Log up-to-date check omitted for brevity; the real rule also requires it.
    fn on_request_vote(&mut self, term: u64, candidate: u32) -> bool {
        self.observe_term(term);
        if term < self.term { return false; }
        if self.voted_for.is_none() || self.voted_for == Some(candidate) {
            self.voted_for = Some(candidate);
            self.reset_timer(); // granting a vote resets the timer
            return true;
        }
        false
    }

    fn on_vote_reply(&mut self, term: u64, granted: bool) {
        self.observe_term(term);
        if self.role == Role::Candidate && term == self.term && granted {
            self.votes += 1;
            if self.votes >= self.majority() {
                self.role = Role::Leader;
                self.elapsed_ms = HEARTBEAT_MS; // heartbeat immediately
            }
        }
    }
}

fn main() {
    let mut nodes: Vec<Node> = (0..3).map(|i| Node::new(i, 3)).collect();
    for _ in 0..1000 {
        let mut outs = vec![];
        for n in nodes.iter_mut() {
            if let Some(o) = n.tick(10) { outs.push((n.id, o)); }
        }
        for (from, o) in outs {
            for i in 0..nodes.len() {
                if nodes[i].id == from { continue; }
                match o {
                    Out::RequestVote { term } => {
                        let g = nodes[i].on_request_vote(term, from);
                        let t = nodes[i].term;
                        let f = nodes.iter().position(|n| n.id == from).unwrap();
                        nodes[f].on_vote_reply(t, g);
                    }
                    Out::Heartbeat { term } => nodes[i].on_heartbeat(term),
                }
            }
        }
        // Election safety: at most one leader per term.
        let mut seen = std::collections::HashSet::new();
        for n in nodes.iter().filter(|n| n.role == Role::Leader) {
            assert!(seen.insert(n.term), "two leaders in term {}", n.term);
        }
    }
    let leaders = nodes.iter().filter(|n| n.role == Role::Leader).count();
    assert_eq!(leaders, 1);
    println!("ok");
}
```

### 17.4 Fencing token check

```rust
use std::collections::HashMap;

#[derive(Debug, PartialEq)]
enum WriteResult { Ok, Fenced { highest_seen: u64 } }

/// The resource (storage) must enforce the check; a lease alone cannot.
#[derive(Default)]
struct Storage {
    highest_token: u64,
    data: HashMap<String, String>,
}

impl Storage {
    fn write(&mut self, token: u64, key: &str, val: &str) -> WriteResult {
        if token < self.highest_token {
            return WriteResult::Fenced { highest_seen: self.highest_token };
        }
        self.highest_token = token; // monotonic: remember the max
        self.data.insert(key.into(), val.into());
        WriteResult::Ok
    }
}

#[derive(Default)]
struct LockService { next_token: u64 }
impl LockService {
    fn acquire(&mut self) -> u64 { self.next_token += 1; self.next_token }
}

fn main() {
    let mut locks = LockService::default();
    let mut st = Storage::default();
    let t1 = locks.acquire(); // client 1 gets token 1, then stalls (GC pause)
    let t2 = locks.acquire(); // lease expires; client 2 gets token 2
    assert_eq!(st.write(t2, "k", "from-2"), WriteResult::Ok);
    // client 1 wakes up, still believes it holds the lock:
    assert_eq!(st.write(t1, "k", "from-1"), WriteResult::Fenced { highest_seen: 2 });
    assert_eq!(st.data["k"], "from-2");
    println!("ok");
}
```

### 17.5 Phi accrual failure detector (simplified)

```rust
use std::collections::VecDeque;

/// Simplified phi accrual detector using an exponential model of
/// inter-arrival times (as Cassandra does): P(later than t) = exp(-t/mean),
/// phi = -log10(P) = t / (mean * ln 10).
struct Phi { window: VecDeque<f64>, cap: usize, last: Option<f64> }

impl Phi {
    fn new(cap: usize) -> Self { Phi { window: VecDeque::new(), cap, last: None } }
    fn heartbeat(&mut self, now_ms: f64) {
        if let Some(l) = self.last {
            if self.window.len() == self.cap { self.window.pop_front(); }
            self.window.push_back(now_ms - l);
        }
        self.last = Some(now_ms);
    }
    fn phi(&self, now_ms: f64) -> f64 {
        let (Some(l), false) = (self.last, self.window.is_empty()) else { return 0.0 };
        let mean = self.window.iter().sum::<f64>() / self.window.len() as f64;
        (now_ms - l) / (mean * std::f64::consts::LN_10)
    }
}

fn main() {
    let mut d = Phi::new(100);
    for i in 0..50 { d.heartbeat(i as f64 * 1000.0); } // 1 s cadence
    let p = d.phi(49_000.0 + 1000.0);
    assert!(p < 1.0);
    let p8 = d.phi(49_000.0 + 18_420.0); // ~18.4 s silent
    assert!((p8 - 8.0).abs() < 0.05, "{p8}");
    println!("ok {p:.2} {p8:.2}");
}
```

## 18. Failure modes at a glance

| Symptom | Likely cause | Metric / evidence | Mitigation |
|---|---|---|---|
| Two nodes both act as leader | Lease expiry during pause; no fencing; clock step | Conflicting writes from two sources; duplicate leader logs | Fencing tokens at the resource; consensus-based election; monotonic timers |
| Cluster elects a new leader every few seconds | Election timeout below network or disk latency tail; leader overloaded; disk `fsync` stalls | Term counter rising; "leader changed" events; `fsync` p99 | Raise election timeout to 5-10x RTT p99; faster WAL disk; Pre-Vote |
| Writes hang, reads work | Lost quorum (majority down or partitioned) | No leader for > timeout; commit index frozen | Restore nodes; never "force new cluster" without understanding data loss |
| Stale reads after a write | Follower reads, LWW skew, or lease read with clock drift | Read returns older version than acked write | ReadIndex or leader reads; bound clock drift |
| Data lost after "successful" write | Acked before majority fsync; `fsync` lies (disk cache); async replication failover | Lost acked entries after failover | Ack only after durable majority; barrier-correct disks; semi-sync |
| Healthy nodes marked dead | Static timeout vs jitter; GC pause; gray failure | Flapping membership; phi spikes | Phi accrual, SWIM indirect probes, tune per environment |
| Replica divergence under same log | Non-deterministic state machine | Checksums differ at same applied index | Resolve nondeterminism in the leader; compare state hashes periodically |
| In-doubt transactions pile up | 2PC coordinator crash | `pg_prepared_xacts` age; lock waits | Coordinator recovery, timeouts, resolve manually, avoid 2PC |
| Duplicate side effects | Retries without idempotency | Same business id twice | Idempotency keys; dedup table in same transaction |
| Metastable collapse after a blip | Retries and rebalancing amplify load | Retry rate > request rate, queue depth grows | Backpressure, retry budgets, load shedding |
| CRDT state grows without bound | Tombstones, per-actor entries never compacted | Replica state size trend | Causal-stability GC, actor-id reuse, periodic checkpoint |

## 19. Labs and project map

Labs live in `labs.md` (the mapping below is the contract; each lab has a falsifiable expectation and a break-it
step). Do the labs in the order of the day plan.

| Lab | Topic | Tooling |
|---|---|---|
| 1 | Raft in the simulator: elections, terms, partitions; read the event trace and explain every leader change | `sdm sim raft` with `--partition` and different `--seed` values |
| 2 | Clock experiments: measure drift and offset, step a clock, see wall-clock vs monotonic timeouts disagree; LWW losing a newer write | Local scripts, optionally containers with adjusted time |
| 3 | Lease-based leader election on Postgres or Redis; break it with a process pause (`SIGSTOP`) and clock skew to produce split brain | `infra/compose/postgres.yml` or `redis.yml`, any language |
| 4 | Fix lab 3 with fencing tokens enforced by the resource; show the stale writer is rejected | Same stack |
| 5 | CRDT convergence: G-counter, PN-counter, OR-set under duplicated, reordered and delayed merges; shuffle-and-replay test | Any language |
| 6 | Gossip dissemination simulation: rounds to full spread versus `N` and fan-out; compare with `log2 N + ln N` | Any language (simulation) |
| 7 | Failure detectors: fixed timeout versus phi accrual under injected jitter; false-positive and detection-time curves | `sdm proxy` latency and jitter faults, `sdm backend` |
| 8 | Linearizability: record histories from a register service (single node vs naive replicated with stale follower reads) and check them | `sdm backend`, `sdm proxy`, your checker |

**Project** (`project.md`): a replicated key-value store using Raft, written in any language, with log
replication, leader election, linearizable reads and writes over HTTP, and optional snapshotting; verified by a
partition-and-crash harness that uses `sdm proxy` between nodes plus a history-recording linearizability checker
that you implement. It ends with the design document from `templates/design-doc.md`.

## 20. Day-by-day plan (1.5-3 h per day; 9 days)

| Day | Focus | Do |
|---|---|---|
| 1 | Failure models, system models, FLP, CAP | Read sections 1-4. Lab 1 part A: run `sdm sim raft` with no partitions and several seeds; record the election count and terms. `drills.md` drills 1-3 (failure classification, "what does the client know after a timeout"). |
| 2 | Time and clocks | Read section 5. Lab 2. Measure your own machine's offset, then run the LWW lost-update experiment. Read the section 6.1-6.2 definitions and hand-compute Lamport and vector timestamps for a 3-process diagram (`drills.md`). |
| 3 | Ordering, quorums | Read sections 6-7. Implement Lamport and vector clocks in your language and port the tests from 17.1. Work the availability formula for `N = 3, 5, 7` and `p = 0.99, 0.999`. Draw the new/old inversion counter-example from section 7. |
| 4 | Consensus I: Paxos intuition, Raft election and replication | Read section 8. Lab 1 part B: inject partitions with `--partition` and narrate each election from the trace. Redraw Figure 8's scenario from memory (`drills.md`). |
| 5 | Leases, fencing, locks | Read sections 9-10. Lab 3 (break it), then lab 4 (fence it). Write down the Redlock argument table in your own words and pick a side with stated assumptions. |
| 6 | Failure detection, gossip, CRDTs | Read sections 12-13. Labs 5, 6 and 7. Implement phi accrual and compare with a fixed timeout. |
| 7 | Transactions, exactly-once, backpressure, testing | Read sections 14-16. Lab 8 (linearizability checker prototype). `drills.md` transaction and exactly-once drills. |
| 8 | Project: design and core Raft | Read `project.md`. Fill in Requirements, Estimation, API, Data model of the design doc. Implement election and log replication; test with the simulator's expectations (one leader per term, no committed entry lost) before touching HTTP. |
| 9 | Project: harness, checker, failure analysis | Add the HTTP layer and linearizable reads (ReadIndex or log reads). Build the partition/crash harness with `sdm proxy`, run your checker, fix what it finds. Finish the design document's Failure analysis section, then do `review.md`. The project may spill into extra sessions. |

## 21. Anti-patterns and interview traps

* **"We use NTP, so timestamps are ordered."** NTP bounds error, does not remove it, and can step. Ask what the
  protocol does when two timestamps are within the error bound.
* **Lock + TTL + "it works in testing."** The bug needs a pause longer than the TTL between check and write. Say
  "fencing token enforced by the resource" before the interviewer asks.
* **Treating a timeout as failure.** It means unknown. Always ask "what if the operation succeeded?"
* **Using 4 or 6 nodes for consensus.** Even sizes raise the quorum without raising fault tolerance.
* **Claiming "CAP says pick two".** It says: during a partition pick consistency or availability; and
  CAP's `C` is linearizability.
* **Reading from the Raft leader without confirming leadership** (stale leader after partition).
* **Committing previous-term entries by counting replicas** (Figure 8).
* **Believing quorum reads (`R + W > N`) give linearizability.** They do not without read repair or a leader, and
  sloppy quorums void the intersection.
* **Putting a database or Redis `SET NX` behind a leader election and calling it consensus.** A single node is
  not fault-tolerant; a replicated one with async replication loses acked state at failover.
* **Using wall-clock `now()` inside the state machine.** Replicas diverge; resolve time at the leader.
* **Retrying without idempotency keys.**
* **Equating "exactly-once" in a vendor's marketing with end-to-end exactly-once effect.** Ask for the boundary.
* **Adding more replicas to fix a latency problem.** A bigger quorum is slower, not faster.
* **Gossip for authoritative data** (who owns a shard, who holds a lock). Gossip is eventual; ownership needs a
  linearizable store.
* Interview prompts to rehearse: "Design leader election for a scheduler"; "Why can't Redis alone give you a
  correct distributed lock?"; "Walk me through what happens in Raft when the leader is partitioned with one
  follower"; "How does Spanner order transactions without a single clock?"; "How would you test this system?"

## 22. Further reading

Books:

* Martin Kleppmann, *Designing Data-Intensive Applications* (O'Reilly, 2017; second edition in progress), chapters
  5 (replication), 8 (the trouble with distributed systems), 9 (consistency and consensus).
* Alex Petrov, *Database Internals* (O'Reilly, 2019), part II on distributed systems: failure detection, leader
  election, consensus, anti-entropy.
* Christian Cachin, Rachid Guerraoui and Luis Rodrigues, *Introduction to Reliable and Secure Distributed
  Programming* (Springer, 2nd ed. 2011).
* Betsy Beyer et al., *Site Reliability Engineering* (O'Reilly, 2016), the chapters on distributed consensus and
  managing critical state.
* Nancy Lynch, *Distributed Algorithms* (Morgan Kaufmann, 1996): the formal reference.

Papers (cited by title and authors above): Lamport, "Time, Clocks, and the Ordering of Events in a Distributed
System" (1978); Fischer, Lynch and Paterson (1985); Dwork, Lynch and Stockmeyer (1988); Lamport, "Paxos Made
Simple" (2001); Ongaro and Ousterhout, Raft (2014) and Ongaro's dissertation; Chandra, Griesemer and
Redstone, "Paxos Made Live" (2007); Burrows, "The Chubby Lock Service for Loosely-Coupled Distributed Systems"
(OSDI 2006); Hunt et al., "ZooKeeper: Wait-free coordination for Internet-scale systems" (USENIX ATC 2010);
DeCandia et al., "Dynamo: Amazon's Highly Available Key-value Store" (SOSP 2007); Corbett et al., "Spanner:
Google's Globally-Distributed Database" (OSDI 2012); Peng and Dabek, "Large-scale Incremental Processing Using
Distributed Transactions and Notifications" (Percolator, OSDI 2010); Herlihy and Wing, "Linearizability: A
Correctness Condition for Concurrent Objects" (1990); Shapiro et al., "Conflict-free Replicated Data Types"
(2011); Hayashibara et al., "The Phi Accrual Failure Detector" (2004); Das, Gupta and Motivala, "SWIM" (2002);
Gilbert and Lynch, "Brewer's Conjecture and the Feasibility of Consistent, Available, Partition-tolerant Web
Services" (2002); Saltzer, Reed and Clark, "End-to-End Arguments in System Design" (1984); Huang et al., "Gray
Failure" (HotOS 2017); Kulkarni et al., "Logical Physical Clocks" (2014); Lowe, "Testing for Linearizability"
(2017).

Posts and talks: Martin Kleppmann, "How to do distributed locking" (2016); Salvatore Sanfilippo, "Is Redlock
safe?" (2016); the Jepsen analyses at jepsen.io; Will Wilson, "Testing Distributed Systems w/ Deterministic
Simulation" (Strange Loop 2014).
