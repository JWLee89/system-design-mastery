# Module 09 review: distributed systems theory and coordination

Part 1 is 22 self-check questions. Answer each in writing (two to five sentences, or a small diagram) before opening the
answer. Part 2 is four interview-style prompts with a scoring rubric. Aim to pass Part 1 at 18 of 22 without notes, and Part 2
at a total of 14 of 18 on at least three of the four prompts.

## Part 1: Self-check questions

**1.** Define safety and liveness with one example each from Raft. Which of the two does FLP say you cannot guarantee in an
asynchronous system, and how does Raft behave when the network misbehaves for a long time?

<details><summary>Answer</summary>

Safety: nothing bad ever happens (for example "at most one leader per term", "a committed entry is never lost"); a violation has
a finite counterexample. Liveness: something good eventually happens ("a leader is eventually elected", "a request eventually
completes"); it can only ever be "not yet". FLP: with one possible crash in a fully asynchronous system no deterministic protocol
can guarantee termination (liveness) together with agreement (safety). Raft keeps safety unconditionally and makes liveness
conditional on partial synchrony (delays eventually bounded relative to the election timeout). During a long partition or
persistent delay beyond the election timeout it stops making progress (no leader, or leader changes forever) but never commits
conflicting entries.
</details>

**2.** State CAP precisely. What do C, A and P mean in the formal statement, and what is the correct question to ask of a system?

<details><summary>Answer</summary>

C is linearizability; A is that every request to a non-failed node eventually gets a non-error response; P is that the network may
lose arbitrarily many messages. During a partition a system cannot be both linearizable and available at every non-failed node.
Since partitions are not optional, the practical question is: *when partitioned, what does each side do?* (refuse some requests, or
answer possibly stale or divergent data). "Pick two of three" is wrong, and CAP says nothing about behavior without a partition
(PACELC: else, latency versus consistency).
</details>

**3.** Why must a lease or lock timer use the monotonic clock rather than the wall clock? Give a failure for each direction of a wall-clock step.

<details><summary>Answer</summary>

The wall clock can jump (NTP step, manual set, leap second, VM resume); the monotonic clock never goes backwards on a machine. A backward step
makes a wall-clock-based timer fire late (the holder believes it holds the lease long after expiry: split brain risk); a forward step
makes it fire early (the holder gives up or a lock service expires leases early, causing spurious failovers). Neither clock is
comparable across machines, so even a monotonic local timer needs a bound on relative drift and margins, and cannot replace fencing.
</details>

**4.** What does a Lamport clock guarantee and not guarantee? What does a vector clock add, and at what cost?

<details><summary>Answer</summary>

If `a -> b` then `L(a) < L(b)`; the converse is false, so equal or ordered timestamps do not tell you whether two events were
concurrent. Vector clocks give `a -> b` iff `V(a) < V(b)` and can detect concurrency, at `O(number of writers)` space per timestamp,
which is why dotted version vectors, pruning, or replica-keyed (not client-keyed) vectors are used. Hybrid logical clocks keep 8-12
bytes, respect happens-before and stay close to wall time, but do not detect concurrency.
</details>

**5.** Why does `R + W > N` not imply linearizability? Give the concrete counterexample and two fixes.

<details><summary>Answer</summary>

With `N = 3`, `W = R = 2`, a write that has reached only replica A (in flight, not yet acknowledged) can be seen by a reader that
contacts A and C (returns the new value), while a later reader contacting B and C returns the old value: a new/old inversion, so no
linearization exists. Fixes: read repair or write-back of the value read to a quorum before returning (ABD), or route operations through a
consensus leader (Raft ReadIndex). Sloppy quorums with hinted handoff additionally void the intersection property.
</details>

**6.** What is the Raft vote rule and which safety property does the log up-to-date condition provide?

<details><summary>Answer</summary>

A server grants its vote if the candidate's term is at least its own, it has not voted for someone else in this term, and the candidate's
log is at least as up to date (higher last term, or equal last term and index at least as large). The log condition provides Leader
Completeness: a candidate that wins has every committed entry (it needed votes from a majority, and any committed entry is on a majority, so some
voter that holds the entry would have refused a candidate lacking it).
</details>

**7.** State the Raft commit rule and describe the Figure 8 scenario that motivates the current-term restriction.

<details><summary>Answer</summary>

A leader commits index `N` when a majority have `matchIndex >= N` **and** `log[N].term == currentTerm`; earlier-term entries commit indirectly.
Figure 8: S1 (term 2) replicates an entry to S2 only and crashes; S5 wins term 3 and appends a different entry at that index; S1 wins
term 4 and replicates its old term-2 entry to a majority. If that counted as committed and S1 crashed, S5 (last term 3 > 2) could win
term 5 and overwrite the entry on the majority. A new leader appends a no-op in its own term so earlier entries commit promptly.
</details>

**8.** Name three correct ways to serve a linearizable read in Raft and the assumption of each.

<details><summary>Answer</summary>

(1) Put the read in the log (one consensus round and log entry per read; no extra assumptions). (2) ReadIndex: record `commitIndex`,
confirm leadership with a heartbeat round to a majority, wait until `lastApplied >= readIndex`, serve (batchable; no extra assumptions;
etcd). (3) Leader lease read: serve locally while the lease (heartbeat acked by a majority plus a drift bound) is valid; no round trip but
assumes bounded clock drift and no stalls, so violated clocks give stale reads. Follower reads are stale unless they obtain a read index from the leader.
</details>

**9.** Why must `currentTerm` and `votedFor` be on disk before replying to an RPC? What goes wrong if `votedFor` is volatile?

<details><summary>Answer</summary>

A node that crashes after voting and restarts with an empty `votedFor` may vote again in the same term for a different candidate, so two
candidates can each collect a majority in one term: two leaders in a term (Election Safety violated). A volatile `currentTerm` lets a node
accept messages from an obsolete leader after a restart. The log must be durable for the same reason: an acknowledged entry that
vanishes from a majority's disks can be lost after a restart.
</details>

**10.** What do Pre-Vote and CheckQuorum each prevent?

<details><summary>Answer</summary>

Pre-Vote: a partitioned node repeatedly times out and inflates its term; on rejoining, its high-term messages force a healthy leader to step down for
no reason. With Pre-Vote a candidate first asks whether it would win without incrementing its term; nodes that still hear a leader refuse. CheckQuorum: a leader
that has not heard from a majority within an election timeout steps down, so a partitioned leader stops claiming leadership (and stops
serving lease reads or accepting writes it cannot commit).
</details>

**11.** Why is adding a voting member to a Raft cluster in one step dangerous, and what are the two safe approaches?

<details><summary>Answer</summary>

Servers switch configurations at different moments, so for a while a majority of the old configuration and a majority of the new one can be
disjoint, allowing two leaders. Safe approaches: joint consensus (`C_old,new` requires separate majorities of both until committed, then `C_new`)
or single-server changes (any majority of the old and new configurations overlap when they differ by one server; with the 2015 fix that a new leader must
commit an entry from its own term before the next change). Operationally add the node as a non-voting learner first so the
voter count and effective fault tolerance do not drop while it catches up.
</details>

**12.** A client holds a distributed lock and passes its own check "do I still hold the lock?" immediately before writing. Why is that insufficient? What is?

<details><summary>Answer</summary>

Between any check and the write there is an unbounded window (GC pause, descheduling, delayed packet), so the lease may expire and be granted to another
client in that window; both then write. Shortening the window reduces the probability, never to zero. What works: a **fencing token** (monotonic integer issued
with each grant) carried by every write and checked atomically by the *resource*, which rejects any token lower than the highest it has seen.
If the resource cannot check, redesign (single writer per partition by consensus) or treat the lock as an efficiency hint only.
</details>

**13.** Summarize the Redlock debate in four sentences and say what you would use for a correctness-critical lock.

<details><summary>Answer</summary>

Redlock acquires a majority of five independent Redis masters with a TTL and uses elapsed time plus a drift allowance to compute validity. Kleppmann argues
its safety depends on timing assumptions (bounded delay, pauses and clock drift) that fail in exactly the incidents that matter, and that it produces no
monotonic token for fencing; Sanfilippo replies that it needs only roughly equal clock *rates*, that checks after acquisition help, and that a random token with
compare-and-set at the resource gives similar protection. For efficiency locks a single Redis (or any simple lock) suffices; for correctness use a consensus-backed
service (etcd, ZooKeeper, Consul) **and** fence at the resource, stating the timing assumptions explicitly.
</details>

**14.** What does a state-machine-replication service require of its state machine, and what goes wrong with `now()` inside `apply`?

<details><summary>Answer</summary>

Determinism: identical command sequences must produce identical states and responses. Consensus only agrees on the *inputs*. If `apply` reads the local clock, a random
generator, or iterates a hash map in unspecified order, replicas diverge silently, and nothing in the protocol can notice (it shows up as differing checksums at the
same applied index). Resolve nondeterminism at the leader before replicating (stamp the time into the command) and compare state hashes periodically.
</details>

**15.** Define linearizability and give two properties that distinguish it from serializability.

<details><summary>Answer</summary>

Every operation appears to take effect atomically at a single point between its invocation and response, and the resulting order respects real time (if A returned before B was
invoked, A is ordered first) and the object's sequential specification. Differences from serializability: it is about single-object operations with a real-time constraint,
while serializability orders multi-object transactions without a real-time requirement; and it is *local* (composable): a history is linearizable iff each object's
sub-history is, which lets you check per key. Strict serializability is serializable plus linearizable.
</details>

**16.** In a linearizability checker, how must an operation that timed out be treated, and what happens if you treat it as failed or drop it?

<details><summary>Answer</summary>

As *indeterminate*: it may have taken effect at any time after its invocation or never, so give it return time infinity and let the search either place it or leave it unplaced. Treating it
as failed (never applied) or dropping it makes the checker reject valid histories whenever a later read observes the value that write wrote (false positives), and can also
hide real violations (false negatives) because it removes writes that could explain or contradict observations.
</details>

**17.** Why does memoization matter in the Wing-Gong search, and what does it key on?

<details><summary>Answer</summary>

Different orders of linearizing the same set of operations reach the same `(set of linearized operations, model state)` pair; the future depends only on that pair, so a failed
pair never needs re-exploring. Without the cache the search is exponential in the number of concurrent operations on a key (the problem is NP-complete in general); with it,
histories of thousands of operations with bounded concurrency per key check in seconds. Partitioning by key (compositionality) reduces concurrency further.
</details>

**18.** What distinguishes a gray failure from a crash, and why do timeout detectors miss it?

<details><summary>Answer</summary>

In a gray failure the component is degraded so that the failure detector (cheap path, such as `/health`) reports healthy while applications experience failures (the real path): disk errors,
packet loss on large flows, a slow dependency. Differential observability is the signature. Detectors miss it because they test liveness of a different code path. Defenses:
end-to-end SLIs, health checks that exercise the real path, peer-reported health and outlier ejection.
</details>

**19.** What does phi accrual output, how is a threshold chosen, and what does SWIM add on top of a failure detector?

<details><summary>Answer</summary>

A continuous suspicion level `phi = -log10(P(heartbeat later than now))` computed from a sliding window of inter-arrival times; the application chooses a threshold (Cassandra defaults to 8) and the detector
adapts to jitter. The threshold trades detection time for false positives; with the exponential model `phi = elapsed / (mean * ln 10)`, `phi = 8` is about 18.4 mean gaps of silence. SWIM separates
detection from dissemination, adds *indirect probes* (ask `k` peers to ping the suspect, to distinguish a dead node from a bad link), a suspicion state with refutation by incarnation number, and piggybacks membership
updates on pings.
</details>

**20.** What do CRDT merges need to satisfy, and what class of invariants can they not enforce?

<details><summary>Answer</summary>

State-based merge must be a join: commutative, associative and idempotent, so replicas converge regardless of order and duplication (strong eventual consistency). They express monotonic
computations only; invariants such as "balance never below zero", "username unique" or "at most one leader" need coordination (CALM theorem: coordination-free implementation iff monotonic). A PN-counter
lets three replicas each sell the last item concurrently and converge to a negative stock.
</details>

**21.** Why does two-phase commit block, and how do Percolator and Spanner avoid a single point of failure in the commit decision?

<details><summary>Answer</summary>

After voting yes a participant has promised to commit if told and cannot unilaterally abort; if the coordinator crashes before delivering the decision, participants are in doubt holding locks until it
recovers. 3PC tries to fix this but assumes a synchronous network and can violate atomicity under partitions. Percolator puts the commit decision in one cell (the primary lock/write record), atomic in the underlying row store, so any
reader that finds a stale lock can resolve it by inspecting the primary (roll forward or back). Spanner makes the coordinator and participants Paxos groups, so a coordinator crash is a leader failover.
</details>

**22.** Why is exactly-once delivery impossible, and what is the standard construction for exactly-once effect? Where is the boundary of Kafka's exactly-once?

<details><summary>Answer</summary>

Two Generals: a sender cannot tell whether a message without an ack was processed, and every ack needs an ack. Construction: at-least-once delivery (retry) plus an idempotent receiver (a unique id recorded atomically with the effect,
a conditional write, or a transactional offset commit). Kafka's idempotent producer and transactions give exactly-once for read-process-write *within Kafka* (output records plus offset commit atomically); an external side effect
(HTTP call, email) is outside the boundary and needs its own idempotency key. The end-to-end argument says the guarantee must be implemented with knowledge at the endpoints.
</details>

---

## Part 2: Interview-style prompts

Each prompt is a 35-45 minute discussion. Rehearse out loud with a whiteboard and a timer, or have a peer play the interviewer. Score yourself or let your peer score
using the rubric below.

### Prompt 1: Design leader election for a distributed job scheduler

"We run 6 scheduler instances; exactly one should dispatch jobs at a time. Jobs write to Postgres and call external APIs. Design leader election. Cover what happens
when the leader is slow, partitioned, or the coordination store fails."

Must-hit points:
* Choice of mechanism with stated assumptions: consensus-backed store (etcd/ZooKeeper/Consul or Postgres with a lease row on a replicated primary) versus Redis `SET NX`; why a single Redis
  with async replication can lose the lock at failover.
* Lease with TTL and renewal; time measured on the monotonic clock anchored at request send; renewal interval about TTL/3; leader stops work when it cannot renew.
* **Fencing token** issued by the lease (revision, sequence) and enforced by the resource (conditional update on the jobs table, `WHERE fence <= $tok`); how to handle the external API that cannot check a token (idempotency keys,
  accept at-least-once, make the job idempotent).
* The pause scenario (GC, SIGSTOP, VM migration) with the timeline; why checking the lease right before the call is insufficient.
* Failure analysis: store down (stop dispatching; do not guess), network partition, clock step, thundering herd of 5 followers racing at expiry (jitter, watch the key), failover time versus TTL
  trade-off (a 10 s TTL means up to ~10 s without a leader), metrics and alerts (no leader for > X s, leader changes per hour, fenced writes counter).
* Whether election is needed at all (alternatives: partition the job space and have each instance own shards via the store; run all instances with idempotent jobs and `SELECT ... FOR UPDATE SKIP LOCKED`).

Red flags: "Redis `SET NX` with a TTL is a distributed lock, so it's safe"; relying on wall-clock timestamps from different machines; no mention of pauses; "use ZooKeeper" with no fencing at the resource.

### Prompt 2: "Why can't Redis alone give you a correct distributed lock?"

"A teammate says: we already run Redis; `SET lock token NX PX 10000` and a Lua compare-and-delete is a distributed lock. Convince me, or convince them otherwise."

Must-hit points:
* Two separate issues: **availability/failover** (single node = SPOF; replica with async replication may not have the key at promotion, so a second client acquires) and **timing safety** (TTL expiry versus process pauses; clock jumps on
  the Redis host or client; no fencing token because the stored value is random, not monotonic).
* Correct and incorrect uses: fine as an *efficiency* lock (a duplicate run costs money, not correctness); not for correctness unless the resource can verify (compare-and-set on the protected data).
* Redlock: what it adds (five independent masters, majority, elapsed-time validity), the Kleppmann and Sanfilippo positions summarized fairly, and the assumptions it still needs (bounded delay, drift, pauses).
* The alternative: consensus-backed lock service with monotonically increasing revision as the fencing token, and the resource enforcing it. Mention Postgres advisory locks (die with the session; a single node) and Kubernetes Lease objects (renewed timestamp; fencing left to the controller).
* A one-minute concrete failure timeline with numbers (TTL 10 s, pause 15 s).

Red flags: calling the problem "rare"; claiming Redlock "solves" it without naming its timing assumptions; claiming consensus alone is enough without fencing at the resource.

### Prompt 3: "Our etcd-like cluster has been changing leaders every 10 seconds since Tuesday's deploy. Diagnose."

"A 3-node Raft-based store. Leader elections roughly every 10 s since a deploy. Clients see intermittent write timeouts. What do you check, in what order, and what are the candidate causes and fixes?"

Must-hit points:
* First: confirm and characterize. Term counter rising, "leader changed" events, which node, who calls elections (timeouts on followers? leader stepping down via CheckQuorum?), correlation with load, disk, GC, network.
* Hypotheses ranked: election timeout too low relative to the tail of heartbeat delivery (should be at least 10x RTT p99; etcd defaults 100 ms heartbeat / 1000 ms election); leader disk `fsync` stalls (WAL on a shared or network disk; p99 `fsync`
  latency above heartbeat interval); CPU starvation or GC pause on the leader; network jitter or packet loss between AZs; a deploy that changed timeouts, slowed the apply loop, or added a large snapshot; clock steps (should not break safety but can affect lease reads).
* Evidence: `fsync` p99 (`wal_fsync_duration` style metric), heartbeat send RTT, proposals pending/failed, apply lag, node CPU steal, `ss`/ping/loss tests, logs showing "failed to send heartbeat on time".
* Fixes: raise election timeout (trade: slower failover), faster disk or separate WAL volume, reduce leader load (move large reads to followers with ReadIndex batching, throttle snapshots), Pre-Vote, fix network.
* Safety statement: data is not corrupted by flapping (FLP/Raft), but availability drops; a metastable feedback loop is possible (elections cause timeouts, retries add load).

Red flags: "increase replicas"; "restart nodes until it stabilizes"; suspecting data corruption without evidence; no mention of `fsync`.

### Prompt 4: "How would you test a replicated key-value store you just wrote?"

"You built a 3-node replicated KV store. Before it goes to production, how do you convince yourself it is correct and what do you claim afterwards?"

Must-hit points:
* The Jepsen architecture: generator, clients recording a history with indeterminate results, nemesis, checker; why unit tests are not enough (interleavings that occur once per billion operations).
* Faults to inject: leader isolation, symmetric and asymmetric partitions, process kill and restart, `SIGSTOP` longer than election timeout and lease, slow disk and slow link, clock steps (both signs), restart with a stale disk, crash during `fsync`.
* Properties to check: linearizability per key (with the algorithm: Wing-Gong plus memoization, indeterminate = infinity), no acknowledged write lost after healing, at most one leader per term, replica convergence, monotonic terms; and that
  the harness *can fail* (plant a stale-read bug and confirm detection).
* Run length and volume: hundreds of thousands of operations per run, many seeds per fault schedule, reproducibility by seed; deterministic simulation as the next level; TLA+ for the protocol core.
* What a pass means: absence of evidence of violations in the explored space, not proof; list the untested areas (power loss with write cache, byzantine faults, very long pauses).

Red flags: only happy-path integration tests; checking "reads return the last written value" without concurrency; ignoring timeouts or dropping them; a harness that was never shown to fail.

### Scoring rubric (use for each prompt)

Score each criterion 0-3. Total 18 per prompt. Target: 14 or more on at least three of the four prompts for staff-level readiness; 16 or more indicates you would lead the design review.

| Criterion | 0 | 1 | 2 | 3 |
|---|---|---|---|---|
| Model and assumptions | Treats the network and clocks as reliable | States "partitions can happen" but does not use it | Names the failure model and timing assumptions of the proposed mechanism | Also says which assumptions are violated in real incidents (pauses, clock steps, gray failure) and what stays safe anyway |
| Mechanism accuracy | Wrong or hand-wavy mechanism | Right names, wrong details | Correct mechanism (terms, quorum, fencing, ReadIndex, as relevant) with minor gaps | Precise, including edge cases (Figure 8, indeterminate ops, `<` versus `<=` for tokens) |
| Failure analysis | Happy path only | Lists failures without consequences | Walks through leader, follower, partition, slow node with detection and user impact | Quantifies (timeouts, TTLs, availability arithmetic) and orders failures by likelihood and blast radius |
| Trade-offs | One solution, no alternatives | Alternatives named, not compared | Compares with criteria tied to requirements | Says what would change the decision and what it costs (latency, quorum size, operability) |
| Evidence and testing | No verification story | "We would test it" | Names specific faults, properties and a checker | Describes a reproducible harness, shows the harness can fail, states what a pass does and does not prove |
| Communication | Disorganized | Correct but rambling | Structured: requirements, design, failures, testing | Draws the key diagram unprompted, states assumptions before details, and asks clarifying questions that change the design |
