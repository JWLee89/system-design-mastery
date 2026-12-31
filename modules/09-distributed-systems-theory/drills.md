# Module 09 drills: distributed systems theory and coordination

Twenty drills: classification, estimation, hand computation, failure walkthroughs and diagrams to redraw from memory.
Do each on paper first, with a timer (suggested time in each heading), then open the answer. Every number in an answer was
recomputed; if yours differs, find which assumption differs before concluding either is wrong. Estimation drills state
their assumptions: keep units on every number.

---

## Drill 1 (5 min): Classify the failure

For each scenario, name the failure model (fail-stop, crash-recovery, omission, timing/performance, gray failure,
Byzantine, partition) and say whether a heartbeat timeout detector will report it correctly.

1. A node's process is killed by the OOM killer and restarted by systemd 4 s later with its disk intact.
2. A JVM stops the world for 22 s during a full collection; the process resumes with all state intact.
3. A disk begins returning corrupted blocks for 1% of reads. The node still answers `/health` with 200.
4. A top-of-rack switch drops all packets between rack A and rack B but each rack is internally fine.
5. A buggy replica sends a vote for a candidate in a term in which it has already voted for someone else.

<details><summary>Answer</summary>

1. **Crash-recovery.** The detector reports it correctly as down during the 4 s (a timeout shorter than 4 s fires), then
   it comes back with durable state (`currentTerm`, `votedFor`, log) and rejoins. Raft assumes exactly this model and needs
   those three items on disk.
2. **Timing (performance) failure, reachable but unresponsive.** The detector will suspect the node after its timeout even
   though it is alive: a *false positive*, which is expected and harmless to Raft safety (the cluster elects another leader),
   but when the paused node was the leader it wakes up believing it still leads until it sees a higher term. This is the
   scenario fencing tokens exist for.
3. **Gray failure** (and, for the corrupted data, a data-integrity fault, not covered by crash models). The health check
   says healthy while applications see errors: the detector is silent although the node is failing. Defense: end-to-end
   checks that read real data, checksums on stored data, outlier ejection.
4. **Network partition** (symmetric between the racks). Each side suspects the other's nodes; correct for each side's
   view, but the detector cannot say which side is "really" down. Quorums, not detectors, decide who may act.
5. **Byzantine** (it violates the protocol). Raft, Paxos and ZooKeeper do not tolerate it; with `f` Byzantine nodes you need
   `3f+1` replicas and a Byzantine protocol (PBFT-style). No timeout detector is relevant. The practical defenses are
   authentication, checksums and treating it as a bug.
</details>

---

## Drill 2 (8 min): What does the client know after a timeout?

A client calls `POST /charge {amount: 50}` and gets no reply within 2 s. (a) List every state of the world consistent with
the timeout. (b) The client retries blindly and the customer is charged twice. State exactly what the client must send and
what the server must store so a retry is safe. (c) Is "exactly-once delivery" achievable? What is?

<details><summary>Answer</summary>

(a) Four states: the request never arrived; it arrived and is queued or executing; it executed and the reply was lost or is
late; it executed and the reply is on its way (the timeout was just too short). The client cannot distinguish them (Two
Generals / lesson 3.3). A timeout means *unknown*, not *failed*.

(b) The client generates a unique idempotency key (a UUID) **before the first attempt**, persists it with the intent, and sends
the same key on every retry (`Idempotency-Key: <uuid>`). The server, in the **same transaction** that applies the charge,
inserts `(key, response)` with a unique constraint (for example `INSERT ... ON CONFLICT DO NOTHING` and checks the row
count); a retry finds the key and returns the stored response without charging again. If the first attempt is still in
flight when the retry arrives, the unique constraint serializes them (the second waits or gets a "in progress" response).

(c) Exactly-once *delivery* is impossible (Two Generals; every ack needs an ack). Exactly-once *effect* is achievable as
at-least-once delivery plus an idempotent receiver, within a defined boundary (Kafka's transactions are exactly-once within
Kafka; an external HTTP call inside the processor still needs its own key).
</details>

---

## Drill 3 (6 min): Quorum arithmetic

(a) Fill in the table: majority size and tolerated failures for `N = 3 ... 9`. (b) A 3-node Raft cluster adds a fourth,
empty, voting node; one original node then fails before the new node has caught up. Is the cluster available? (c) Why is a
6-node cluster a poor choice compared with 5 or 7?

<details><summary>Answer</summary>

(a) Majority is `floor(N/2) + 1`; tolerated failures is `N - majority`.

| N | 3 | 4 | 5 | 6 | 7 | 8 | 9 |
|---|---|---|---|---|---|---|---|
| Majority | 2 | 3 | 3 | 4 | 4 | 5 | 5 |
| Tolerated failures | 1 | 1 | 2 | 2 | 3 | 3 | 4 |

(b) **No.** A 4-node configuration needs 3 acknowledgements. With one original node down, the two remaining originals plus
the empty new node make exactly 3, but the new node cannot acknowledge a new entry until the leader has backed
`nextIndex` up and copied its whole log (the consistency check fails until then). Until it catches up the cluster
has only 2 usable voters of the 3 required: it tolerates **0** failures during that window, less than the 1 failure the 3-node
cluster tolerated. Hence: add new members as non-voting learners first, promote after they catch up.

(c) 6 nodes need 4 votes and tolerate 2 failures, the same as 5 nodes, with one more machine to pay for and one more replica to
wait on (a bigger quorum means a slower median commit). Even sizes also make the availability worse than the next lower odd
size under independent failures (drill 4: N = 4 is less available than N = 3).
</details>

---

## Drill 4 (10 min): Quorum availability, with arithmetic

Nodes fail independently, each is up with probability `p`. The cluster is available when a majority is up. Compute the
unavailability for `N = 3, 4, 5, 7` at `p = 0.99` and `p = 0.999`, as a fraction and as seconds per year (365 days).
Then write the closed form for `N = 3` by hand.

<details><summary>Answer</summary>

For `N = 3`, majority 2: available iff at least 2 are up.
`A = 3 p^2 (1-p) + p^3`. At `p = 0.99`: `3 * 0.9801 * 0.01 + 0.970299 = 0.029403 + 0.970299 = 0.999702`, so
unavailability `1 - A = 2.98e-4`, i.e. `2.98e-4 * 31,536,000 s = 9,398 s` per year, about **2.6 hours**. At `p = 0.999`:
`3 * 0.998001 * 0.001 + 0.997002999 = 0.002994003 + 0.997002999 = 0.999997002`, unavailability `2.998e-6`, **94.5 s/yr**.

All cases (verified by the program below):

| N (majority) | p = 0.99 unavailability | p = 0.99 per year | p = 0.999 unavailability | p = 0.999 per year |
|---|---|---|---|---|
| 3 (2) | 2.98e-4 | 9,398 s (2.6 h) | 2.998e-6 | 94.5 s |
| 4 (3) | 5.92e-4 | 18,670 s (5.2 h) | 5.992e-6 | 189.0 s |
| 5 (3) | 9.85e-6 | 310.6 s (5.2 min) | 9.985e-9 | 0.31 s |
| 7 (4) | 3.42e-7 | 10.8 s | 3.49e-11 | 0.001 s |

Takeaways: going from 3 to 5 nodes buys about 30x less downtime at `p = 0.99` (and about 300x at `p = 0.999`), because you need three simultaneous
failures instead of two; 4 nodes is **worse** than 3 (more machines that can fail, same one-failure tolerance), which is why you
never run even sizes. These numbers assume independence; correlated failures (one rack, one bad deploy) dominate in
practice, which is why replicas are spread across failure domains and 7 is rarely worth it.

```rust
/// Probability that at least `m` of `n` independent nodes (each up with probability `p`) are up.
fn at_least(n: u32, m: u32, p: f64) -> f64 {
    let mut total = 0.0;
    for k in m..=n {
        total += choose(n, k) * p.powi(k as i32) * (1.0 - p).powi((n - k) as i32);
    }
    total
}

fn choose(n: u32, k: u32) -> f64 {
    (0..k).fold(1.0, |acc, i| acc * (n - i) as f64 / (i + 1) as f64)
}

fn main() {
    const YEAR_S: f64 = 365.0 * 86_400.0;
    for p in [0.99, 0.999] {
        for n in [3u32, 4, 5, 7] {
            let majority = n / 2 + 1;
            let down = 1.0 - at_least(n, majority, p);
            println!("p={p} n={n} majority={majority} unavailability={down:.3e} downtime={:.1} s/yr", down * YEAR_S);
        }
    }
}
```
</details>

---

## Drill 5 (6 min): The NTP offset formula

A client sends an NTP request at its local time `t0 = 10.000 s`. The server receives it at server time `t1 = 10.130 s` and
replies at `t2 = 10.131 s`. The client receives the reply at its local time `t3 = 10.021 s`. Compute the offset of the
client relative to the server, the round-trip delay, and the error bound. Then say what is learned if the outbound path took 18
ms and the return path 2 ms.

<details><summary>Answer</summary>

Offset `= ((t1 - t0) + (t2 - t3)) / 2 = ((0.130) + (0.110)) / 2 = 0.120 s`: the **server is 120 ms ahead** of the client,
so the client should add 120 ms to its clock. Delay `= (t3 - t0) - (t2 - t1) = 0.021 - 0.001 = 0.020 s`.

The error bound is `delay / 2 = 10 ms`: the estimate assumes the two directions took equal time. If outbound was 18 ms and
return 2 ms (total 20 ms, consistent with the delay), the true offset is `(t1 - t0) - 18 ms = 130 - 18 = 112 ms`, so the
estimate was off by 8 ms, inside the 10 ms bound. Asymmetric routes produce irreducible error, bounded by half the round trip.
</details>

---

## Drill 6 (10 min): Drift, uncertainty and commit wait

(a) A quartz clock with 200 ppm drift and one with 10 ppm: how far does each wander in a day? (b) How long until a 200 ppm
clock is 1 ms off a perfect one? If two clocks drift in opposite directions at 200 ppm each, how long until they differ by 1
ms? (c) A TrueTime-like service polls time masters every 30 s and assumes worst-case drift of 200 ppm between polls; what is the
extra uncertainty it must add just before the next poll? (d) If the total uncertainty `epsilon` is 4 ms, how long is a Spanner-style
commit wait, and what is the maximum commit rate for transactions that serialize on one hot row if the row lock is held during
the wait?

<details><summary>Answer</summary>

(a) `200e-6 * 86,400 s = 17.28 s` per day; `10e-6 * 86,400 s = 0.864 s` per day.
(b) `1e-3 s / 200e-6 = 5 s`. Opposite directions: relative rate 400 ppm, `1e-3 / 400e-6 = 2.5 s`.
(c) `200e-6 s/s * 30 s = 6 ms` just before a poll (a sawtooth from about 0 to 6 ms, plus a roughly 1 ms master uncertainty: the
Spanner paper reports `epsilon` of about 1 to 7 ms, matching).
(d) Commit wait is about `2 * epsilon = 8 ms` (wait until the chosen timestamp is certainly in the past). A hot row serializing
commits at one per `8 ms` allows at most `1 / 0.008 = 125` commits/s on that row, regardless of cluster size. Uncertainty is
paid for in latency and contention: smaller `epsilon` (better clocks) directly raises hot-key throughput.
</details>

---

## Drill 7 (12 min): Lamport and vector clocks by hand

Three processes A, B, C start with all counters at 0. Events, in the order in which each process executes them (message
sends and receives are paired):

* A: `a1` local; `a2` send `m1` to B.
* B: `b1` local; `b2` receive `m1`; `b3` send `m2` to C.
* C: `c1` local; `c2` receive `m2`; `c3` send `m3` to A.
* A: `a3` receive `m3`.

(a) Lamport timestamps for all nine events. (b) Vector timestamps `[A, B, C]`. (c) List every concurrent pair. (d) Find a pair
that shows the Lamport clock cannot detect concurrency.

<details><summary>Answer</summary>

Rules: local/send: `L += 1`; receive: `L = max(L, msg) + 1`; vectors: increment own component on every event, pointwise max on receive.

| Event | Lamport | Vector `[A,B,C]` |
|---|---|---|
| a1 | 1 | [1,0,0] |
| a2 (send m1) | 2 | [2,0,0] |
| b1 | 1 | [0,1,0] |
| b2 (recv m1) | `max(1,2)+1 = 3` | [2,2,0] |
| b3 (send m2) | 4 | [2,3,0] |
| c1 | 1 | [0,0,1] |
| c2 (recv m2) | `max(1,4)+1 = 5` | [2,3,2] |
| c3 (send m3) | 6 | [2,3,3] |
| a3 (recv m3) | `max(2,6)+1 = 7` | [3,3,3] |

(c) Concurrent pairs (neither vector dominates): `a1||b1`, `a1||c1`, `a2||b1`, `a2||c1`, `b1||c1`, `b2||c1`, `b3||c1`: seven
pairs. Everything else is ordered (for example `a1 -> b2` since `[1,0,0] <= [2,2,0]`, and `c1 -> a3`).

(d) `b1` (Lamport 1) and `a2` (Lamport 2) are concurrent, yet `L(b1) < L(a2)`; `c1` (1) and `b3` (4) likewise. Lamport timestamps
satisfy `a -> b => L(a) < L(b)` but not the converse, so they cannot distinguish "before" from "concurrent". Vector clocks can.
</details>

---

## Drill 8 (8 min): Last-write-wins and a fast clock

Replica X's clock is 4 s ahead of true time; replica Y's clock is exact. Writes are resolved by timestamp. (a) X accepts
`v=A` at true time 100 s. Y accepts `v=B` at true time 102.5 s. Who wins after merge and what happens to the client who wrote B?
(b) How late (true time) must Y's write be to win? (c) Name two fixes and the guarantee each gives.

<details><summary>Answer</summary>

(a) A is stamped `100 + 4 = 104 s`, B is stamped `102.5 s`: **A wins**, though B was later. B's client got a success
and the write is silently discarded; nothing errors.
(b) Y wins only if its stamp exceeds 104: true time more than **4 s** after X's write (`t > 104 s`). Any write within 4 s of X's
write on the same key is lost.
(c) **Hybrid logical clocks**: preserve causality (if Y had seen A before writing B, B's HLC is greater regardless of skew) but
still order causally unrelated writes by skewed physical time. **Single writer per key (or consensus)**: no conflicts to
resolve. A bounded-uncertainty clock with commit wait (TrueTime) gives real-time ordering but needs special hardware and a
bound.
</details>

---

## Drill 9 (10 min): Raft commit latency and throughput

A 3-node Raft group, entries of 1 KiB. The leader appends and `fsync`s locally while sending `AppendEntries` in parallel; a
commit needs the leader plus one follower (2 of 3). Follower processing time is its own `fsync`. Assume network RTT is
the full round trip and ignore CPU. Compute the commit latency, the single-client serial throughput (one request at a time), and
the batched throughput for each case:
(1) NVMe, `fsync` 0.4 ms, RTT 0.6 ms (same AZ). (2) Network disk, `fsync` 4 ms, RTT 0.6 ms. (3) Leader plus two
followers each in a different region, follower RTTs 80 ms and 90 ms, `fsync` 1 ms. For (2) also compute throughput if
the leader batches 50 entries per `AppendEntries` and per `fsync`.

<details><summary>Answer</summary>

Commit latency `= max(leader fsync, RTT + follower fsync)` for the fastest follower (leader's fsync overlaps with the
round trip).

1. `max(0.4, 0.6 + 0.4) = 1.0 ms`. Serial throughput `1 / 1.0 ms = 1,000 ops/s`.
2. `max(4, 0.6 + 4) = 4.6 ms`. Serial `1 / 4.6 ms = 217 ops/s`. With 50-entry batches each cycle still takes about 4.6 ms but
   commits 50 entries: `50 / 4.6 ms = 10,870 ops/s` (disk and network bandwidth permitting: 10,870 x 1 KiB is about 11 MB/s).
3. The fastest follower is the 80 ms one: `max(1, 80 + 1) = 81 ms`; serial `12 ops/s`. Latency is set by the *nearest*
   follower of the majority, not the farthest (90 ms does not matter), but it is a WAN round trip on every commit.

Lessons: group commit and pipelining, not faster CPUs, are how Raft throughput scales; disk `fsync` often sets the floor (case 2);
placing a majority in one region is the usual latency fix and trades away region-level fault tolerance.
</details>

---

## Drill 10 (6 min): Which replica sets the pace?

Leader plus four followers (`N = 5`) with RTTs of 2, 40, 80 and 90 ms; `fsync` is 1 ms everywhere. (a) What is the commit
latency? (b) The same leader with `N = 3` and followers at 2 ms and 80 ms? (c) What does that say about adding replicas "for
safety"?

<details><summary>Answer</summary>

(a) Majority of 5 is 3: the leader plus **two** follower acks. The second-fastest follower is the 40 ms one:
`40 + 1 = 41 ms`. (b) Majority of 3 is 2: leader plus the one fastest follower, `2 + 1 = 3 ms`. (c) A bigger quorum is slower, not
faster: the 5-node group pays 41 ms versus 3 ms here because the second ack must come from a distant replica. Replicas add
fault tolerance (drill 4) and cost commit latency when the extra quorum members are far; choose the topology (for example
3 close replicas plus asynchronous far learners) from the failure you must survive.
</details>

---

## Drill 11 (6 min): Phi accrual thresholds

A detector uses the exponential model `phi = elapsed / (mean_gap * ln 10)`. Heartbeats arrive every 500 ms on average. (a) After how
much silence does `phi` reach 3? 8? (b) With mean gap 1 s, how much silence at `phi = 8`? (c) A fixed-timeout detector uses 2 s.
Under what mean gap is phi = 8 equal to 2 s of silence?

<details><summary>Answer</summary>

`ln 10 = 2.302585`. (a) `phi = 3`: `3 * 0.5 * 2.302585 = 3.45 s`. `phi = 8`: `8 * 0.5 * 2.302585 = 9.21 s`. (b) `8 * 1.0 *
2.302585 = 18.42 s` (the lesson's number). (c) `mean = 2 / (8 * 2.302585) = 0.1086 s`, so a mean gap of about 109 ms.
Interpretation: the threshold scales with the observed mean gap, so the detector tolerates proportionally longer silences on
slow links; but the exponential model is pessimistic for links with bounded jitter and makes `phi = 8` slow to fire (Lab 7).
</details>

---

## Drill 12 (8 min): Gossip versus all-to-all heartbeats

(a) Estimate the rounds for a rumor to reach all `N = 1,000,000` nodes with push gossip, fan-out 1, using `log2(N) + ln(N)`.
With a 200 ms gossip interval, how long is that? (b) Per round, how many messages does the cluster send in the saturated
phase for fan-out 1, and per node? (c) How many messages per second would all-to-all heartbeats at 1 s intervals generate
for `N = 1,000,000`? For `N = 100`?

<details><summary>Answer</summary>

(a) `log2(10^6) = 19.93`, `ln(10^6) = 13.82`, sum **33.7 rounds**; at 200 ms that is **6.7 s**. (Simulation of this model gives
a result about 0-3 rounds above the asymptotic estimate at smaller N; lab 6.)
(b) In the saturated phase every node sends `k = 1` message per round: `10^6` messages per round cluster-wide, which is 1
message per node per round, constant in `N` (at a 200 ms interval: 5 messages/s per node, 5 million/s cluster-wide).
(c) All-to-all: `N(N-1) = 999,999,000,000`, about **1e12 messages per second** for 1 s heartbeats: impossible. For `N = 100`:
`100 * 99 = 9,900` messages/s: trivial. This is why small consensus groups use all-to-all (or leader-to-followers) heartbeats and
big fleets use gossip or SWIM.
</details>

---

## Drill 13 (6 min): Fencing token trace

A lock service issues tokens 33, 34, 35. The storage rejects a write whose token is **less than** the highest it has seen.
Writes arrive in this order, labeled `(token, payload)`: `(34, a)`, `(33, b)`, `(35, c)`, `(35, d)`, `(34, e)`. (a) Which are
accepted? (b) What changes if the rule is "reject if token <= highest"? (c) Which of these arrivals is the pause-and-resume
bug?

<details><summary>Answer</summary>

(a) Highest starts at 0 (or 32). `(34,a)`: accepted, highest 34. `(33,b)`: rejected (33 < 34). `(35,c)`: accepted, highest 35.
`(35,d)`: accepted (35 is not less than 35). `(34,e)`: rejected. **Accepted: a, c, d. Rejected: b, e.**
(b) With `<=` rejection, `(35,d)` is also rejected, and so is the *holder's own second write*: a leader that writes more than
once with the same token would fence itself. The correct operator is `<` (accept `>=`), as in Lab 4.
(c) `(33,b)` and `(34,e)` are late writes from holders that lost the lock (the 33 holder paused; 34's holder was superseded
by 35). The resource, not the clients' clocks, is what makes them harmless.
</details>

---

## Drill 14 (6 min): Lease conservatism

A client sends its lease acquire at monotonic time `t_send`. The server grants a 10 s TTL. The client assumes a worst-case relative
clock rate error of 1% and wants a 500 ms safety margin. (a) When must it stop acting as leader (relative to `t_send`)? (b) Why
is `t_send` and not the reply arrival time the right anchor? (c) The client's process then freezes for 12 s mid-operation, just
after passing its own check at `t_send + 5 s`. Does the rule save you?

<details><summary>Answer</summary>

(a) `t_send + TTL * (1 - 0.01) - 0.5 s = t_send + 9.9 - 0.5 = t_send + 9.4 s`.
(b) The server started the 10 s countdown somewhere between receiving the request and sending the reply; the client only knows the
request left at `t_send`. Anchoring at `t_send` (earlier) makes the client's deadline earlier than the server's: the safe
direction. Anchoring at the reply arrival would extend the client's belief past the server's expiry by up to a full round trip.
(c) **No.** The check at `t_send + 5 s` passed; after the freeze the write happens at `t_send + 17 s`, past the server's expiry at
`t_send + 10 s`. No check-then-act pattern can close this gap; only a fencing token enforced by the resource does.
</details>

---

## Drill 15 (10 min): Two-phase commit

Four participants and a coordinator. `fsync` is 1 ms, RTT 1 ms, all participants in parallel. (a) How many messages does a
committed transaction send, and how many forced log writes? (b) What latency does the client see if it is acknowledged at the
commit point, and if it is acknowledged after all participants confirm? (c) The coordinator crashes after collecting 4
yes-votes but before telling anyone. What state are the participants in, what do they hold, and what are the ways out? (d)
Which Postgres view shows the orphan, and what cleans it?

<details><summary>Answer</summary>

(a) Messages: prepare (4) + votes (4) + commit (4) + acks (4) = `4N = 16`. Forced writes: each participant forces a prepare record
and a commit record (`2 * 4 = 8`) plus the coordinator's commit decision (1) = **9** (the coordinator may also write a
non-forced end record).
(b) Prepare phase: coordinator-to-participant half RTT, participant fsync, reply: `1 ms RTT + 1 ms fsync = 2 ms`. Coordinator forces the
commit record: `+1 ms = 3 ms`, which is the commit point; acking the client there gives **3 ms**. Waiting for the commit phase
as well (participant commit fsync + RTT: another `2 ms`) gives **5 ms**.
(c) All four are **in doubt**: they voted yes, so they cannot abort unilaterally (the coordinator might have told someone to commit)
and cannot commit (a participant cannot know that every other participant voted yes, and the coordinator may have decided abort for some other reason). They hold their
row locks and block until the coordinator recovers and re-sends the decision, or an operator resolves them manually. Ways out: coordinator
recovery from its log (the decision is logged before any commit message); a replicated coordinator (Paxos Commit, Spanner's
Paxos-group coordinators); or a cooperative termination protocol asking other participants (which helps only if one of them has learned the decision).
(d) `SELECT gid, prepared, owner FROM pg_prepared_xacts ORDER BY prepared;` shows prepared transactions; `COMMIT PREPARED 'gid'`
or `ROLLBACK PREPARED 'gid'` resolves them. An orphan holds locks and blocks vacuum from removing dead rows older than its snapshot.
</details>

---

## Drill 16 (6 min): Retry amplification

A request passes through three tiers (gateway, service, database client). Each tier retries up to 3 total attempts (1 try plus 2 retries)
on failure. The database becomes slow and every database call fails after timing out. (a) How many database calls does one user request
cause? (b) If baseline is 1,000 user requests/s, how many database calls/s, and how does that interact with a database that is
failing from overload? (c) What retry policy bounds this?

<details><summary>Answer</summary>

(a) `3 * 3 * 3 = 27` calls at the bottom per user request (each of 3 attempts at the gateway triggers 3 at the service,
each triggering 3 at the database client). (b) `1,000 * 27 = 27,000` calls/s, a 27x load multiplier arriving at the exact
component that is already struggling: a metastable collapse (retries keep it overloaded after the original trigger is gone;
module 10). (c) Retry at **one** layer only (usually the outermost that has an idempotency key), use jittered exponential
backoff, a **retry budget** (for example retries limited to 10% of recent request volume, so worst case amplification is
1.1x), and propagate deadlines so downstream tiers do not retry work whose caller has already given up.
</details>

---

## Drill 17 (10 min): Is this history linearizable?

Register `x` starts at 0. Each operation is `(client, operation, [invoke, return])`. For each history say linearizable or not;
if yes give an order of linearization points; if not, say which constraint fails.

History A:
`P1: write(1) [0, 20]`, `P2: read -> 1 [5, 8]`, `P3: read -> 0 [10, 12]`, `P4: read -> 1 [25, 30]`.

History B:
`P1: write(1) [0, 20]`, `P2: read -> 0 [5, 8]`, `P3: read -> 1 [10, 12]`, `P4: read -> 1 [25, 30]`.

<details><summary>Answer</summary>

**A is not linearizable.** `P2` read 1 and returned at 8, so `write(1)` must be linearized before time 8 (it is the only write, and its
linearization point lies within `[0, 20]`; it must precede `P2`'s point, which is at most 8). `P3` starts at 10, after `P2`
returned, so `P3` is ordered after `P2`, hence after `write(1)`, and must read 1, but it read 0. This is a new/old inversion:
a value was observed and then un-observed. (A reader that went to a lagging replica produces exactly this.)

**B is linearizable.** Choose points: `P2` reads 0 at about 6 (before the write takes effect), `write(1)` at about 9-10, `P3`
reads 1 at 11, `P4` reads 1 at 27. Each point is inside its operation's interval, and the sequential register is satisfied. The write
overlaps both early reads, so either value is legal for `P2`; but once someone has read 1 (`P3`, interval entirely after `P2`'s), nobody
later may read 0.
</details>

---

## Drill 18 (8 min): Merge these CRDTs

(a) G-counters over replicas `{a, b, c}`: replica 1 has `{a:3, b:1}`, replica 2 has `{a:2, b:4, c:1}`. Compute the merge and the counter value, and check
idempotence. (b) PN-counter: `P = {a:5, b:2}`, `N = {a:1, b:2}` at one replica; another replica has `P = {a:4, b:3}`, `N = {a:1, b:1, c:2}`. Merge
and give the value. (c) OR-set: replica R1 adds `x` (tag `(1,1)`), then syncs to R2. R1 removes `x`; concurrently R2 adds `x` (tag `(2,1)`). After a full
merge, is `x` in the set? Which tags are tombstoned?

<details><summary>Answer</summary>

(a) Pointwise max: `{a: max(3,2)=3, b: max(1,4)=4, c: max(0,1)=1}`; value `3 + 4 + 1 = 8`. Merging again with either input gives the same
state (idempotent), and the order of merging does not matter (commutative).
(b) `P`: `{a: max(5,4)=5, b: max(2,3)=3}` sum 8. `N`: `{a: max(1,1)=1, b: max(2,1)=2, c: 2}` sum 5. Value `8 - 5 = 3`.
(c) **Yes, `x` is present.** R1's remove tombstones only the tags it had observed, `(1,1)`; R2's concurrent add created `(2,1)`, which no
remove observed. After merge: adds `{(x,(1,1)), (x,(2,1))}`, tombstones `{(1,1)}`; `(2,1)` is live, so `x` is in the set
(add-wins). A remove-wins design would need a different semantics; choose deliberately.
</details>

---

## Drill 19 (15 min): Failure walkthrough: the leader is partitioned with one follower

A 5-node Raft cluster S1-S5, leader S1 in term 4, commit index 10 on all nodes. A partition separates `{S1, S2}` from `{S3, S4, S5}`.
A client sends `PUT x=1` to S1 right after the partition. Describe, in order: (a) what S1 does with the write and what the client sees; (b)
what the other side does and when; (c) what a `GET x` sent to S1 and to S3 returns if reads are ReadIndex-based; (d) what
happens at heal, to the log entry S1 appended and to the client's write; (e) how the picture changes with and without CheckQuorum;
(f) what safety property would be violated if S1 answered the `GET` from its local state machine.

<details><summary>Answer</summary>

(a) S1 appends `(term 4, x=1)` at index 11 and sends `AppendEntries` to S2, S3, S4, S5. S2 receives it, so index 11 is on **2 of 5**
servers; the majority is 3, so S1 **cannot commit** it. The server never acks the client; it answers `504` after its commit timeout
(indeterminate, since the entry might still be committed later by some leader, though here it will not).
(b) S3, S4, S5 stop hearing heartbeats. After a randomized election timeout (for example 300-600 ms) the first to fire, say S3, becomes a
candidate in **term 5**, votes for itself and asks S4 and S5, whose logs (through index 10, term 4) are no more up to date than S3's:
they grant. 3 of 5 votes: S3 is leader in term 5 and appends a no-op at index 11 (term 5). It commits (3 of 3 reachable acks)
and now serves writes.
(c) `GET x` at S1: ReadIndex needs a heartbeat round acknowledged by a majority; S1 reaches only S2 (2 of 5), so the read **does not
complete** (503/504). It must not return `200`. `GET x` at S3: S3 confirms leadership with S4 and S5 and returns the committed value (not 1).
(d) On heal S1/S2 receive S3's `AppendEntries` with term 5 > 4, step down to follower. S3's `prevLogIndex = 10` matches, then the new entry at
index 11 is `(term 5, no-op)` while S1 has `(term 4, x=1)` at index 11: conflict, so S1 **deletes** index 11 and everything after, and appends S3's
entries. The write `x=1` was never committed and disappears. The client that got `504` must treat the outcome as unknown; if it retries
with the same `(client id, seq)` the cluster applies it at most once, and since the first attempt never committed, the retry applies it
once.
(e) **With CheckQuorum**, S1 notices within one election timeout that it has not heard from a majority and steps down on its own, so it
stops claiming leadership (and returns "no leader"/redirects) long before the heal. **Without it**, S1 believes it is leader for the whole partition,
accepting writes it can never commit and (if reads are unsafe) serving stale reads; safety is still intact because commit requires a
majority.
(f) **Linearizability**: after S3 commits a new value for `x` and acks it to a client, a later read at S1 would return the old
value: a stale read that goes backwards relative to a completed write. That is the bug `--unsafe-local-reads` plants in the project, and
the checker's `bad-stale` self-test has the same shape.
</details>

---

## Drill 20 (20 min): Redraw from memory

Without looking, draw and annotate: (1) the Raft Figure 8 scenario with five servers S1-S5 across four timeline steps (a)-(d) and say why the
"commit by counting replicas" rule is unsafe; (2) the lease-expiry bug as a sequence diagram with three participants plus a
resource and show where the fencing token stops it; (3) the 2PC sequence with the in-doubt window marked. Check against the answers.

<details><summary>Answer</summary>

**(1) Figure 8.** Log slots show the term of each entry; index 1 is term 1 on every server.

```
(a) S1 leader, term 2.   S1: [1,2]  S2: [1,2]  S3: [1]  S4: [1]  S5: [1]       index 2 (term 2) on S1, S2 only
(b) S1 crashes. S5 wins  S1: [1,2]  S2: [1,2]  S3: [1]  S4: [1]  S5: [1,3]     term 3 (votes S3, S4, S5);
    term 3, appends 3.                                                          index 2 (term 3) only on S5
(c) S5 crashes. S1 back, S1: [1,2,4] S2: [1,2]  S3: [1,2] S4: [1]  S5: [1,3]   S1 wins term 4 (votes S1,S2,S3),
    term 4, re-replicates                                                        copies index 2 (term 2) to S3:
    index 2 to S3.                                                               now on S1,S2,S3 = a MAJORITY
(d1) UNSAFE rule: S1 counts index 2 on 3 of 5 and commits it, then crashes. S5's log ends in term 3 > term 2 of S2/S3,
     so S5 is "more up to date": it wins term 5 with votes from S2, S3, S4, S5 and overwrites index 2 on S1, S2, S3 with
     its term-3 entry. A "committed" entry was lost: State Machine Safety violated.
(d2) SAFE rule: S1 may only count replicas for entries of ITS OWN term. It replicates index 3 (term 4) to a majority; then index
     3 is committed and index 2 is committed indirectly (Log Matching). Now S5's last term (3) < 4 loses every election against a
     server with the term-4 entry (and that entry is on a majority), so index 2 cannot be overwritten.
```
That is also why a new leader appends a no-op in its own term immediately.

**(2) Lease bug and fence.**

```
C1 -> Lock: acquire(ttl 10 s)          Lock -> C1: granted, token 33
C1: check lease valid (t = 1)  ... C1 pauses (GC / SIGSTOP) ... (t = 10: lease expires)
C2 -> Lock: acquire                    Lock -> C2: granted, token 34
C2 -> Storage: write(x = B, token 34)  Storage: highest = 34, OK
(t = 25) C1 resumes, still "holds" the lock
C1 -> Storage: write(x = A, token 33)  Storage: 33 < 34 -> REJECT   <- the fence; without it A overwrites B
```
The check at t = 1 and the write at t = 25 cannot be made atomic from the client side; the resource's monotonic comparison is the only
atomic point.

**(3) 2PC.**

```
Coordinator          Participant A         Participant B
   prepare ---------->                                      (A, B log PREPARED, hold locks)
   prepare ------------------------------>
   <--------- vote yes
   <------------------------------ vote yes
   log COMMIT (commit point)       <-- if the coordinator crashes anywhere from the first vote to delivery of the
   commit ----------->                  decision, A and B are IN DOUBT: they cannot commit or abort, and they hold
   commit ------------------------------>  locks until the coordinator returns or an operator resolves them
   <--------- ack
   <------------------------------ ack
```
</details>
