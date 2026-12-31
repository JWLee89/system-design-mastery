# Module 09 labs: distributed systems theory and coordination

Eight labs, each 1.5-3 hours. Every lab has a falsifiable expectation and a "Break it" step. Numbers marked
"hardware-dependent" are ranges from a typical laptop running Docker Desktop (a Linux VM; fsync, clock and scheduling
behavior differ from bare metal). Several labs are about *time*, so your measurements will vary more than usual: run
each experiment 3 times and report the range.

All labs are language-agnostic. Where you must write code (a worker, a replica, a checker, a simulator), the lab states
the behavior as HTTP, SQL, CLI or file contracts and gives an acceptance check. Use any language, or shell. The lesson
(`README.md`) has Rust sketches for Lamport and vector clocks, CRDTs, Raft election logic, fencing and phi accrual;
read them for the mechanism, but you are not required to use them.

## Conventions and common setup

Run everything from the repository root. Scratch data lives outside the repo in `/tmp/m09`.

```sh
(cd tools && cargo build --release)            # builds tools/target/release/sdm
export PATH="$PWD/tools/target/release:$PATH"
mkdir -p /tmp/m09

export PGSTACK=infra/compose/postgres.yml      # PostgreSQL 16, service "postgres", user/password/db = app/app/app, port 5432
pq() { docker compose -f "$PGSTACK" exec -T postgres psql -U app -d app -X -q "$@"; }
```

If `pq` fails with "no such service", run `docker compose -f "$PGSTACK" ps --services` and adjust. `pq` reads SQL from
stdin when you use `pq <<'SQL' ... SQL` or `pq -f -`; psql does not interpolate `:variables` inside `-c` strings, so
the labs substitute shell variables into the SQL text instead.

Seeds used (record the seed next to every result): `sdm sim raft` seeds 1-20 and 101-300; `sdm gen keys` seeds 51
(Lab 5) and 81 (Lab 8). Labs that use your own randomness must take a `--seed` flag so that a failing run can be replayed.

Data volume guidance (the labs that process streams use constant memory, so the full path is bounded by time and disk
only):

| Lab | Quick path | Full path | Notes |
|---|---|---|---|
| 1 (Raft simulator) | 20 seeds x 60 s simulated | 200 seeds x 10 min simulated | simulated time, so seconds of wall clock |
| 2 (clocks) | 60 offset samples, 1,000 LWW writes | 3,600 samples (1 h), 1M LWW writes | |
| 3-4 (leases, fencing) | 1 lease, 1 protected row, ~100 writes | 100 leases, 10,000 protected rows, 1M writes | Postgres: 1M rows is about 100 MB |
| 5 (CRDTs) | 1M update ops, 1,000 keys | 20M-100M ops (`--count 20m` to `100m`), 1,000 to 100,000 keys | 100M ops is about 2 GB of CSV |
| 6 (gossip) | N = 1,000 to 100,000, 100 runs | N up to 1,000,000, 20 runs | |
| 7 (failure detectors) | 10 min of 10 Hz heartbeats (6,000 samples) | 6 h (216,000 samples) | |
| 8 (linearizability) | 2,000 operations | 100,000 operations, 5 to 500 keys | checker cost grows with concurrency per key |

---

## Lab 1: Raft in the simulator, narrate every leader change

**Goal.** Observe elections, terms and leader changes in a deterministic Raft simulation, predict what a partition will do
before you run it, and learn to read a trace well enough to explain each leader change and each non-change.

**Prerequisites / setup.** The common setup above. No Docker needed. Read lesson section 8.2 (terms, election, commit
rule, Pre-Vote, CheckQuorum) first. `sdm sim raft --help` prints the flags; the contract guarantees `--nodes`,
`--duration`, `--partition "at=5s,len=3s,groups=1|2,3"` and `--seed`, and that the output reports elections, terms,
leader changes, committed entries and any safety violation. Save every run to a file; the exact output layout is
whatever your build prints, so your first task is to document it.

**Tasks.**
1. Healthy cluster, no partition: for seeds 1 to 20 run
   `sdm sim raft --nodes 5 --duration 60s --seed $s > /tmp/m09/healthy-$s.txt`. Write down, for each seed, the number of
   elections, the final term, the number of leader changes and the committed entries. Write one paragraph describing the
   output format (which lines, which fields) so that later tasks can be scripted with `grep`.
2. Determinism: run seed 7 twice and `diff` the outputs. They must be identical. Run seed 8 and confirm the output differs.
3. Predict, in writing, before running: in a 5-node cluster with a stable leader, what happens for each of
   (a) partition that isolates one follower for 10 s, (b) partition that isolates the *leader* alone for 10 s,
   (c) partition `groups=1,2|3,4,5` for 10 s, (d) the same with the leader on the 2-side. Predict leader changes, whether
   terms rise, whether commits continue and on which side, and what happens at the instant of healing.
4. Run each prediction on seeds 1 to 5 with `--partition "at=10s,len=10s,groups=..."` (the leader's id is visible in the
   baseline trace for that seed; choose groups accordingly). Compare to your predictions and explain every discrepancy.
5. Terms and healing: for case (a), compare the final term with the healthy baseline for the same seed. If the isolated
   follower's repeated timeouts inflated the term, the healthy leader was forced to step down when it rejoined. Check
   whether your build's trace shows that disruption, which tells you whether the simulator models Pre-Vote (lesson 8.2).
   Record which you observed.
6. Safety sweep: run seeds 101 to 300 (full path: 10 min simulated) with a random-looking partition of your choice and
   `grep` for the safety-violation line your task 1 identified. Count violations. The contract says there should be none.

**What to measure.** Per run: elections, final term, leader changes, committed entries, time from partition start to a
new leader (if the trace gives timestamps), and violations. Across seeds: mean, min and max elections in a healthy run
(`sdm util histogram` on one number per line).

**Expected observations (shapes, not exact; flagged as simulator-dependent).**
* Healthy runs: a small number of elections (most seeds one, occasionally two or three because of a split vote), final term
  equal to the number of elections that produced or failed to produce a leader, and no violations. Seeds differ because
  election timeouts are randomized.
* (a) Isolated follower: no leader change in a cluster with Pre-Vote; without Pre-Vote, expect a term jump at healing and
  possibly one extra leader change. The majority side keeps committing throughout.
* (b) Isolated leader: the majority side elects a new leader after roughly one election timeout (hundreds of ms to
  about a second, depending on the simulator's timeouts); the old leader cannot commit; at healing it steps down on seeing
  the higher term. Entries the old leader appended while isolated are never committed and are discarded.
* (c) 2|3 split with the leader on the 3-side: no leader change, commits continue. (d) leader on the 2-side: same as (b).
* Violations: zero.

**Break it.** Run `--nodes 4 --partition "at=10s,len=20s,groups=1,2|3,4"` (a 2-2 split) and `--nodes 6` with a 3-3 split.
Expect zero commits on both sides for the whole partition and rising terms on both sides (nobody can win a majority:
3 of 4 and 4 of 6 are needed). Then compare `--nodes 4` against `--nodes 3` for a one-node partition and write down why
the 4-node cluster tolerates no more failures than the 3-node one (lesson 7, 21).

**Reflection questions.**
1. Why can a partitioned minority leader keep *thinking* it is the leader, and what stops it from corrupting committed data?
2. In case (a), which Raft mechanism (Pre-Vote, CheckQuorum, neither) would have prevented a disruption at healing, and
   what does each cost?
3. Why does the trace show terms but never needs wall-clock time to establish "who is the leader"?
4. FLP says consensus cannot be guaranteed to terminate in an asynchronous system. Where in your 2-2 split did you observe
   the liveness half of that statement, and why is safety intact anyway?

**Cleanup.** `rm -rf /tmp/m09/healthy-*.txt`

---

## Lab 2: Clocks: offset, drift, wall versus monotonic, and last-write-wins losing a newer write

**Goal.** Measure real clock error, show that a timeout built on the wall clock breaks when the clock steps, and
reproduce the last-write-wins lost update and its fix with hybrid logical clocks (HLC).

**Prerequisites / setup.** The common setup. Docker is used only to compare host and container clocks.

```sh
docker run --rm alpine true          # pull the image once
```

**Tasks.**
1. Host versus container offset, with the NTP formula. Pick any command that prints nanoseconds since the epoch on the host
   (for example `python3 -c 'import time;print(time.time_ns())'` or `perl -MTime::HiRes=time -e 'printf "%d\n", time*1e9'`).
   In a loop of 60 iterations record `t0` (host), run `docker run --rm alpine date +%s%N` (that value is `tc`), record `t3`
   (host). Offset estimate: `tc - (t0 + t3) / 2`; the error bound is `(t3 - t0) / 2`, because the request and reply paths
   are not symmetric. Write `offset_ms,bound_ms` for each iteration to `/tmp/m09/offsets.csv`, then run
   `cut -d, -f1 /tmp/m09/offsets.csv | sdm util histogram -`. Note that `docker run` overhead is hundreds of ms, so the
   bound is large; repeat with `docker exec` into one long-running container (`docker run -d --name m09-c alpine sleep 3600`)
   and compare the bound.
2. Host versus NTP: query an NTP source with a tool you have (Linux: `chronyc tracking` and `chronyc sources`; macOS:
   `sntp time.apple.com`; anywhere: `ntpdate -q pool.ntp.org`) 10 times and record the reported offset and delay. Compute
   the drift you would accumulate per day at 10, 50 and 200 ppm (`ppm * 1e-6 * 86400` seconds).
3. Wall versus monotonic timers. Write a program with an injectable clock that implements `wait_until_elapsed(5 s)` twice:
   once using wall-clock readings and once using a monotonic reading. Test with a *fake* clock source: both clocks start
   at 0 and tick together, except that at monotonic time 2 s the wall clock steps back by 30 s. Required output, one line
   per timer: `wall-timer fired at monotonic=<t>` and `mono-timer fired at monotonic=<t>`. Acceptance: the mono-timer fires at
   5 s; the wall-timer fires at 35 s (5 s plus the step) or never, depending on your implementation, and you can say which.
   Then repeat with a forward step of +30 s at 2 s: the wall timer now fires early, at about 2 s.
4. LWW lost update. Build two replica processes, each started as `replica --port P --clock-offset-ms OFFSET` with this
   contract:
   * `PUT /v/{key}` with a text body stores `(value, ts)` where `ts` = local wall clock milliseconds plus `OFFSET`; responds
     `200 {"ts": <ts>}`.
   * `GET /v/{key}` returns `200` with the value and a header `X-Ts: <ts>`, or `404`.
   * `POST /sync?from=HOST:PORT` pulls every key from the peer and keeps, per key, the entry with the higher `ts` (ties
     broken by the lower port).
   Start replica X (port 7001, offset +4000) and replica Y (port 7002, offset 0). Scenario S1: `PUT k=A` to X; wait 2 s;
   `PUT k=B` to Y (B is causally later in real time and nobody told Y about A); `POST /sync` both directions; `GET k` from both.
   Scenario S2: `PUT k=A` to X; `POST /sync` on Y from X (Y now *knows* A); wait 2 s; `PUT k=B` to Y; sync both ways; `GET k`.
5. Fix S2 with HLC. Change the timestamp to the HLC pair `(l, c)` from lesson 6.3 (physical component = local clock plus
   `OFFSET`; the replica updates its HLC on receiving a synced entry), compared lexicographically. Re-run S1 and S2.
6. Optional, risky on a shared machine: step the clock of a *throwaway* Linux VM or container host (not your laptop)
   backwards by 30 s with `date -s` while your task 3 program (real clock sources) runs. On Docker Desktop this changes
   the VM clock and affects all containers, so only do it on a disposable VM.

**What to measure.** `offset_ms` and `bound_ms` distributions (tasks 1, 2); firing time of each timer in each scenario
(task 3); which value `GET k` returns on each replica after sync, per scenario, per timestamp scheme (tasks 4, 5); number
of silently discarded writes over 1,000 repetitions of S2 with LWW and with HLC.

**Expected observations.**
* Task 1: host-container offset from under 1 ms to a few hundred ms (hardware-dependent; Docker Desktop's VM clock can lag
  the host by seconds after a sleep/wake cycle). The `docker run` bound is 100-1,000 ms; the `docker exec` bound is
  tens of ms. Never trust an offset smaller than its bound.
* Task 2: sub-ms to tens of ms offsets and delays on a home network. Drift per day: 10 ppm = 0.864 s, 50 ppm = 4.32 s,
  200 ppm = 17.28 s.
* Task 3: wall-timer after a backward step fires at 35 s (or never); mono-timer fires at 5 s. After a forward step
  the wall timer fires near 2 s.
* Task 4: with LWW, S1 returns `A` on both replicas after sync (X's write is stamped about 4 s ahead of Y's), although `B`
  was later in real time. S2 also returns `A`: causality (Y had seen A before writing B) is ignored. In both cases the
  write of `B` was acknowledged to the client and then silently lost.
* Task 5: S2 returns `B` everywhere (Y's HLC jumped past X's `ts` when it synced A, so B's `l` is at least A's `l` and its
  counter is higher). S1 still returns `A`: HLC preserves causality, not real-time order between causally unrelated
  writes; that needs a bounded-uncertainty clock (TrueTime) or a single writer.

**Break it.** Raise X's offset to +60000 ms and run S2 under HLC. Expect `B` to still win (causality is intact) but note
that Y's HLC `l` is now about 60 s ahead of Y's wall clock, and every later write on Y carries that distance. Then
write directly to Y with offset 0 from a *client that never talked to X*, 30 s later: its timestamps are still smaller
than Y's HLC, so the HLC (not the wall clock) is what orders it. Observe that one runaway clock drags the whole cluster's
logical time forward, and describe how a production system bounds this (reject timestamps more than a maximum offset ahead).

**Reflection questions.**
1. Your task 1 bound was larger than the offset you measured. What does that say about how much to trust the estimate?
2. Why does task 3's wall-clock timer fail in both directions, and which Linux clock would you use for a lease timer?
3. What additional information does S2 have that S1 lacks, and why does HLC use it while a wall clock cannot?
4. Which operations in your own systems depend on cross-machine wall-clock ordering? How would you find out?

**Cleanup.** `docker rm -f m09-c 2>/dev/null; pkill -f 'replica --port' 2>/dev/null; rm -f /tmp/m09/offsets.csv`

---

## Lab 3: Lease-based leader election on Postgres, and how to produce split brain

**Goal.** Build leader election from a lease row, demonstrate that a process pause longer than the TTL produces two
writers believing they are leader, and measure the damage.

**Prerequisites / setup.**

```sh
docker compose -f "$PGSTACK" up -d
until docker compose -f "$PGSTACK" exec -T postgres pg_isready -U app -d app; do sleep 1; done
pq <<'SQL'
DROP TABLE IF EXISTS lease, protected, write_log;
CREATE TABLE lease (
  name       text        PRIMARY KEY,
  holder     text        NOT NULL,
  token      bigint      NOT NULL,
  expires_at timestamptz NOT NULL
);
CREATE TABLE protected (
  id     int    PRIMARY KEY,
  val    text   NOT NULL,
  writer text   NOT NULL,
  fence  bigint NOT NULL DEFAULT 0
);
INSERT INTO protected VALUES (1, 'init', 'none', 0);
CREATE TABLE write_log (
  seq    bigserial   PRIMARY KEY,
  writer text        NOT NULL,
  token  bigint      NOT NULL,
  at     timestamptz NOT NULL DEFAULT clock_timestamp()
);
SQL
```

The three statements every worker uses (the database clock, `now()`, is the only clock that decides expiry):

```sql
-- ACQUIRE: returns one row (the new token) only if the lease is free or expired; zero rows otherwise.
INSERT INTO lease (name, holder, token, expires_at)
VALUES ('leader', 'A', 1, now() + interval '10 seconds')
ON CONFLICT (name) DO UPDATE
  SET holder = EXCLUDED.holder, token = lease.token + 1, expires_at = EXCLUDED.expires_at
  WHERE lease.expires_at < now()
RETURNING token;

-- RENEW: returns a row only if we still hold the lease and it has not lapsed.
UPDATE lease SET expires_at = now() + interval '10 seconds'
WHERE name = 'leader' AND holder = 'A' AND token = 1 AND expires_at > now()
RETURNING expires_at;

-- UNFENCED WRITE (the bug): no token check at the resource.
UPDATE protected SET val = 'from-A', writer = 'A' WHERE id = 1 RETURNING id;
```

**Tasks.**
1. Manual walk-through with two terminals (`pq` in each). Terminal A: acquire as `A` (1 row, token 1). Terminal B: acquire
   as `B` immediately (0 rows). Wait 11 s. Terminal B: acquire (1 row, token 2). Terminal A, which "was paused": do the
   unfenced write. Query `SELECT * FROM protected`. Record what happened and how many seconds A believed it was leader.
2. Write a worker with this CLI contract. `worker --name NAME --ttl 10s --renew-every 3s --interval 1s --seed S` loops forever:
   acquire if not leader; renew every `--renew-every`; when it holds a lease, every `--interval` do
   `check, delay, write`: (i) check locally that the lease is still valid (using its own monotonic clock from just before
   the acquire request, `t_send + ttl`), (ii) sleep `$CHECK_TO_WRITE_DELAY_MS` (default 0), (iii) in one transaction run the
   unfenced write and `INSERT INTO write_log(writer, token) VALUES (NAME, <my token>)`. It prints one log line per
   acquire, renew, lost lease and write, each with its token. Renewal must run in a background thread or timer, independent
   of the write loop, so that only a real freeze of the whole process stops it. Acceptance: start `A` alone; within 2 s `lease.holder='A'`
   and `write_log` grows at about 1 row/s; stop `A` with SIGTERM, start `B`; `B` acquires only after the lease lapses.
3. Create split brain with a pause. Start `A` with `CHECK_TO_WRITE_DELAY_MS=20000` and `B` normally. `A` becomes leader
   first (start it first). The moment `A` logs "check ok, sleeping before write", freeze it: `kill -STOP <pid of A>`.
   Wait for `B` to take over (token 2, about 10 s) and write for a few seconds. Then `kill -CONT <pid of A>` and watch.
4. Quantify: run this SQL.
   ```sql
   SELECT count(*) AS stale_writes_accepted
   FROM write_log w
   WHERE w.token < (SELECT max(p.token) FROM write_log p WHERE p.seq < w.seq);

   SELECT writer, token, at FROM write_log ORDER BY seq DESC LIMIT 5;
   SELECT * FROM protected;
   ```
5. Clock-skew variant (no root needed). Give the worker an env var `CLOCK_OFFSET_MS` that is added to every wall-clock
   reading it takes, and make its local validity check compare `expires_at` (fetched with the acquire) to its *own wall
   clock* instead of the monotonic one. Run `A` first with `CLOCK_OFFSET_MS=-8000`, `--renew-every 0s` (renewals disabled,
   standing in for a renewal path that is failing) and no write delay, then start `B` normally. The lease lapses at 10 s, B
   takes it, but A's clock is 8 s behind, so A believes its lease is valid for 8 s longer than it is.
6. Full path: 20 workers, 100 leases (`name = 'leader-<n>'`) and 10,000 protected rows; one `SIGSTOP`/`SIGCONT`
   cycle per minute on a random worker for 30 minutes, chosen with `--seed 3`. Report stale writes per hour.

**What to measure.** `stale_writes_accepted` (task 4); the split-brain window (time between B's first token-2 write and
A's last token-1 write); final `protected.writer`; renewals missed; for task 6, stale writes per pause event.

**Expected observations.**
* Task 1: A's write succeeds even though B holds the lease. The database accepts it because `protected` has no idea who is
  leader. `protected.writer = 'A'` afterwards.
* Task 3: `write_log` shows token 2 rows from B, then at least one token-1 row from A after `CONT` (A's first action after
  waking is the write it had already decided to make). `stale_writes_accepted >= 1` and typically exactly 1 per pause, as
  A's next renew fails and it stops. The window equals `pause length - TTL` plus up to one `--interval`.
* Task 5: with `CLOCK_OFFSET_MS=-8000` A keeps writing for about 8 s after its lease expired, and B's writes interleave with
  A's: `stale_writes_accepted` is roughly `8 s / interval` (about 8 at `--interval 1s`).
* Task 6: stale writes scale with the number of pauses that exceed the TTL, not with load.

**Break it.** The experiment *is* the break. As a second break, kill the Postgres container mid-run
(`docker compose -f "$PGSTACK" restart postgres`) and describe what each worker does with in-flight acquire/renew calls.
Observe that a worker that cannot reach the database must stop acting as leader by its local deadline, and that this local
deadline is exactly the timing assumption you are betting on.

**Reflection questions.**
1. Where is the unavoidable gap in "check lease, then write"? Would a 10 ms gap be safe? Would a 0 ms one be?
2. The lease logic used the *database's* clock. Why did the pause still break it?
3. Which of your tasks would behave differently if A had been killed instead of paused?
4. Name one use of this lease where a stale write only wastes work. What property makes it safe?

**Cleanup.** `pkill -f 'worker --name'`; keep the stack running for Lab 4, otherwise `docker compose -f "$PGSTACK" down -v`.

---

## Lab 4: Fencing tokens enforced by the resource

**Goal.** Repair Lab 3 by making the protected resource reject stale tokens, show that it stays safe under the same pause
and clock-skew faults, measure the overhead, and show that fencing is only as strong as the monotonicity of the token source.

**Prerequisites / setup.** The Lab 3 stack, schema and worker (reuse them; do not rebuild).

```sh
pq -c "TRUNCATE write_log; UPDATE protected SET val='init', writer='none', fence=0 WHERE id=1; DELETE FROM lease;"
```

The fenced write (the only change; a worker passes its token as `$TOK`):

```sql
UPDATE protected SET val = 'from-A', writer = 'A', fence = 1
WHERE id = 1 AND fence <= 1
RETURNING id;      -- zero rows means "fenced: you are stale"
```

**Tasks.**
1. Add a mode `--fenced` to the worker. In that mode the write is the fenced statement above with the worker's token,
   and the `write_log` insert happens in the same transaction *only if the update returned a row*. If it returned zero
   rows, the worker logs `FENCED token=<t>`, drops leadership and goes back to acquiring.
2. Manual proof. Repeat Lab 3 task 1 with the fenced statement: A has token 1, B has token 2. B writes with `fence = 2`
   (accepted), then A writes with `fence = 1` (zero rows). Confirm `SELECT fence, writer FROM protected` shows `2, B`.
3. Re-run Lab 3 task 3 (pause) and task 5 (clock skew) with `--fenced`. Run the `stale_writes_accepted` query. It must be
   0, and `A`'s log must contain `FENCED`.
4. Overhead. Compare unfenced and fenced single-row update throughput with `pgbench`, which runs inside the container.
   ```sh
   printf "UPDATE protected SET val = 'x', writer = 'bench' WHERE id = 1;\n" > /tmp/m09/unfenced.sql
   printf "\\\\set tok 5\nUPDATE protected SET val = 'x', writer = 'bench', fence = :tok WHERE id = 1 AND fence <= :tok;\n" > /tmp/m09/fenced.sql
   docker compose -f "$PGSTACK" cp /tmp/m09/unfenced.sql postgres:/tmp/unfenced.sql
   docker compose -f "$PGSTACK" cp /tmp/m09/fenced.sql postgres:/tmp/fenced.sql
   docker compose -f "$PGSTACK" exec -T postgres pgbench -n -c 4 -j 2 -T 30 -f /tmp/unfenced.sql -U app app
   docker compose -f "$PGSTACK" exec -T postgres pgbench -n -c 4 -j 2 -T 30 -f /tmp/fenced.sql -U app app
   ```
   Run each three times. Full path: spread over 10,000 rows (change the script to pick `id` with `\set id random(1, 10000)` after
   inserting 10,000 rows with `INSERT INTO protected SELECT g, 'init', 'none', 0 FROM generate_series(2, 10000) g;`).
5. A non-atomic check. Implement the check as two statements (`SELECT fence`, then if OK an unconditional `UPDATE`), no
   transaction around them. Using two `pq` sessions and `pg_sleep`, interleave a stale writer between the two statements
   of a fresh writer so the stale write lands last. Show the final row has the stale writer. Then show that the
   single conditional `UPDATE ... WHERE fence <= $tok` cannot be interleaved this way.
6. Token source failure. Simulate the lock service "losing state" (restored from an old backup):
   `UPDATE lease SET token = 1, expires_at = now() - interval '1 second' WHERE name = 'leader';` after B has written
   with token 2 (the lease is also marked expired, as it would be after a restore). Start a new worker `C`: it acquires and
   receives token 2 again because `token + 1` restarts from 1, while B may still be running with token 2. Observe which
   writes are accepted.

**What to measure.** Stale writes accepted (must be 0); `FENCED` count; pgbench tps and latency average for fenced versus
unfenced (3 runs each); rows accepted in task 5 with the non-atomic check; writes accepted from the reused token in task 6.

**Expected observations.**
* Tasks 2, 3: 0 stale writes; the stale worker logs `FENCED` exactly once per pause. The correctness no longer depends on
  how long the pause was or on any clock.
* Task 4: the fenced and unfenced scripts differ by under 5% (hardware-dependent noise is larger than the effect); both
  are bounded by commit fsync and single-row lock contention, typically hundreds to a few thousand tps with 4 clients on
  one hot row. The conditional `WHERE` is free compared to the write itself.
* Task 5: the two-statement version admits the stale write (final writer is the stale one).
* Task 6: the second holder `C` is issued a token that the resource has already surpassed or equals; with `fence <= tok`, equal tokens
  are accepted, so both token-2 holders can write: fencing was defeated by a token source that is not monotonic across
  its own failures.

**Break it.** Task 5 and task 6 are the breaks. A third: change the check to `fence < $tok` (strict). Observe that the same
holder's second write with the same token is now rejected, and say why `<=` is the right operator for a holder that writes
repeatedly.

**Reflection questions.**
1. Which component of your design must be consensus-backed for fencing to hold, and what would you use in production for
   the token (etcd revision, ZooKeeper `zxid`, a Postgres sequence on a replicated primary)?
2. The resource must participate. List three resources you operate that cannot check a token. For each, what is the
   alternative (single writer by construction, idempotent operation, STONITH)?
3. A conditional write needs the token stored next to the data. What does that cost in storage for 1B rows, and where
   could you keep it instead (per-partition)?
4. Kleppmann and Sanfilippo disagree about whether a random token and compare-and-set is equivalent to a monotonic
   one. Using your task 6 result, state exactly what monotonicity buys you.

**Cleanup.** `docker compose -f "$PGSTACK" down -v; rm -f /tmp/m09/*.sql`

---

## Lab 5: CRDT convergence, and the shuffle-and-replay test

**Goal.** Implement a G-counter, a PN-counter and an OR-set, prove convergence empirically under duplicated, reordered and
delayed merges, and see exactly what a CRDT cannot enforce.

**Prerequisites / setup.** The common setup. No Docker. Generate the update stream:

```sh
sdm gen keys --count 1m --keyspace 1000 --dist zipf:1.1 --read-ratio 0.0 --seed 51 --no-header --out /tmp/m09/ops.csv
head -3 /tmp/m09/ops.csv          # columns: ts_offset_ms,op,key
# Full path: --count 20m (about 400 MB) up to --count 100m (about 2 GB); process by streaming, never load it whole.
```

Treat every row as one update of counter `key`, whatever its `op` value.

**Tasks.**
1. Implement a program `crdt-sim --replicas 3 --seed S --ops /tmp/m09/ops.csv --out DIR` that assigns row `i` (0-based) to
   replica `i mod 3`, applies it as `inc(key)` on that replica's G-counter map, and at the end writes each replica's local
   state to `DIR/replica-<r>.csv` (`key,value`, one row per key; value is that replica's *view*, the sum of its entries).
2. Merge protocol: replicas exchange full state with `merge(other)` (pointwise max per `(key, replica)`). Implement a
   scheduler that, given `--seed`, produces a random sequence of merge deliveries `(from, to)` in which each message may be
   delivered 0, 1 or 2 times and in any order, followed by a final reliable all-pairs round. After the final round
   write the converged states to `DIR/final-<r>.csv`.
3. Check convergence with the contract's checksum: `sdm util checksum DIR/final-0.csv`, `final-1.csv`, `final-2.csv` must all
   print the same value, and that value must equal the checksum of the exact totals computed independently
   (`cut -d, -f3 /tmp/m09/ops.csv | sort | uniq -c | awk '{print $2","$1}'` produces them; compare as `key,value` rows, the files have no header).
4. Shuffle-and-replay: run task 2 with seeds 1 to 20; all 20 final checksums must be identical (merge order and duplication
   must not matter).
5. PN-counter: the same stream, but every 3rd row is a `dec` instead of an `inc`. Re-run the convergence check and compare
   to the exact net totals.
6. OR-set: treat each key as an element; rows with `i mod 7 = 0` are `remove(key)` on the replica that owns the row,
   others are `add(key)`. Implement the add-wins semantics from lesson 13. Run with 20 seeds, and show the converged sets
   are identical. Then construct the add/remove concurrency by hand for one key and show that the add survives.
7. Inventory oversell: three replicas each start with a PN-counter `stock = 10` (as one `inc` of 10 on replica 0, merged
   to all). Each replica independently runs `if value > 0: dec` until it sees 0, with no merges in between. Merge all.
   Report the final value.

**What to measure.** Number of distinct final checksums over 20 seeds (must be 1); exact-total match (yes/no); merge
bytes if replicas exchange full state (size of a 1,000-key state; compare to op-based delta size); throughput in
updates per second per replica; for the OR-set, total tag count and tombstone count at the end.

**Expected observations.**
* Tasks 3 to 6: one checksum for all replicas and all seeds, equal to the exact totals (counters) or to the add-wins set.
* Task 7: each replica sells 10 locally, so the merged stock is `10 - 30 = -20`: the CRDT converged to a state that violates
  the invariant "stock >= 0". Convergence is not correctness of invariants.
* Throughput: millions of updates per second per replica for in-memory maps (hardware-dependent). One G-counter state of
  1,000 keys x 3 replicas is a few tens of KB.
* OR-set tombstones grow with the number of removes and never shrink without garbage collection.

**Break it.** Change `merge` of the G-counter from pointwise `max` to pointwise `+`. Re-run task 4: with duplicated merge
deliveries the totals exceed the exact counts and different seeds produce different checksums, because `+` is not
idempotent. Then restore `max` but make the scheduler *drop* the final reliable round: the replicas have not converged
(checksums differ) until the round runs: eventual consistency needs eventual delivery.

**Reflection questions.**
1. Which of commutative, associative and idempotent does each broken variant violate, and how does your test detect it?
2. How would you enforce `stock >= 0` while keeping most decrements coordination-free (escrow, reservations)? What is the
   CALM-theorem statement of why a pure CRDT cannot?
3. Why must the OR-set's tags be unique across replicas, and what breaks if two replicas reuse a tag?
4. A G-counter keyed by replica id grows with the number of replicas that ever wrote. What would you do with clients as writers?

**Cleanup.** `rm -rf /tmp/m09/ops.csv /tmp/m09/crdt-*`

---

## Lab 6: Gossip dissemination, rounds versus N and fan-out

**Goal.** Simulate push gossip, compare the rounds-to-full-spread with `log2(N) + ln(N)`, and see how fan-out, message loss
and dead nodes move it.

**Prerequisites / setup.** The common setup. No Docker. Write a program `gossip-sim --nodes N --fanout K --loss P --dead F
--runs R --seed S` implementing this model exactly: in round 1 one random live node knows the rumor. In each round every
node that knew the rumor *at the start of the round* picks `K` peers uniformly at random (any node but itself, dead nodes
included, with replacement), and for each pick the message is lost with probability `P`; a delivered message to a live
uninformed node informs it for the *next* round. A fraction `F` of nodes is dead from the start (they never learn and never
send). Output one line per run: `rounds_to_all_live`, and also `rounds_to_half`. Pipe the first column to
`sdm util histogram -` to get percentiles.

**Tasks.**
1. Compute the prediction `log2(N) + ln(N)` for `N = 1,000; 10,000; 100,000; 1,000,000`.
2. For `K = 1, P = 0, F = 0` run 100 runs each at N = 1,000 and 10,000, 20 runs at 100,000, and 5 at 1,000,000 (full path;
   about 1M-element bit arrays, a few seconds per run in a compiled language). Compare the means to the prediction.
3. Fan-out: at N = 1,000 and N = 10,000 run `K = 1, 2, 3`. Report the ratio `rounds(K) / rounds(1)`.
4. Loss: N = 1,000, `K = 1`, `P = 0.2` and `0.5`.
5. Dead nodes: N = 1,000, `K = 1`, `F = 0.1` and `0.3` (rounds counted over *live* nodes).
6. Bandwidth: for each run record total messages sent. Compute messages per node per round and total messages at
   completion, for `K = 1` and `K = 3`.
7. Convergence curve: for one run at N = 100,000, print the informed fraction after each round. Identify the three phases
   (slow start, exponential growth, slow tail).

**What to measure.** Mean, p50, p99 and max of rounds-to-all-live; rounds-to-half; total messages; informed fraction versus round.

**Expected observations (from a reference implementation of this exact model; use your own numbers).**
* Predictions: about 16.9, 22.5, 28.1 and 33.7 rounds for N = 10^3 ... 10^6.
* Measured means for `K = 1`: about 17.9 (range 16-21) at N = 1,000, 23.7 (22-28) at 10,000 and 28.6 (27-31) at 100,000: the prediction
  is within 0 to about 3 rounds, slightly low, since it is an asymptotic result.
* Rounds-to-half is about 55-60% of the rounds-to-all: most of the time is the tail, where each remaining node must
  be hit by chance.
* Fan-out 2 at N = 1,000 needs about 10-11 rounds and fan-out 3 about 8: `K` shortens the exponent, not by a factor of `K`
  (about 0.6x for `K = 2`, 0.45x for `K = 3`), while the message cost scales with `K`.
* 20% loss adds about 4 rounds at N = 1,000 and 30% dead nodes adds about 5.

**Break it.** Make the rumor-spreading adversarial: (a) start it at a node that, in the first round, picks a dead node (set
`F = 0.9` with `N = 1,000`) and observe stalls and the variance explosion; (b) allow a Byzantine node to inject a *different*
rumor with a higher version number at round 5 and observe that every honest node adopts it (gossip has no authentication
of content). Describe what SWIM-style protocols and authenticated membership add.

**Reflection questions.**
1. Why does gossip's per-node load stay constant as N grows, while all-to-all heartbeats grow as N^2?
2. At a 1 s gossip interval and N = 1,000,000, how long is a cluster-wide update visible for, and what does that imply for
   using gossip for shard ownership or leader identity?
3. Where in your curve would you place anti-entropy (push-pull digest exchange) to cut the tail?

**Cleanup.** `rm -rf /tmp/m09/gossip-*`

---

## Lab 7: Failure detectors, fixed timeout versus phi accrual

**Goal.** Measure false-positive rate and detection time of a fixed-timeout detector and a phi-accrual detector under
changing network jitter, and observe a gray failure in which the health check says "healthy" while the application is broken.

**Prerequisites / setup.**

```sh
sdm backend --port 9201 --name hb-target &
sdm proxy --listen :9202 --upstream 127.0.0.1:9201 --admin :9203 &
sdm util wait-http http://127.0.0.1:9202/health --timeout 30s
curl -s http://127.0.0.1:9203/faults          # inspect the initial (empty) fault state
```

Write `hb-probe --target http://127.0.0.1:9202/health --period 100ms --duration 600s --out /tmp/m09/hb.csv`, which sends one
request every 100 ms *without waiting for the previous reply* (so a slow reply does not delay the next probe) and appends
`arrival_ms,latency_ms,status` (monotonic milliseconds since start; `status` is the HTTP code or `timeout` after 2 s) for
each reply. Then write `hb-detect --in /tmp/m09/hb.csv --mode fixed --timeout 250ms` and `--mode phi --threshold 8 --window 100`
which replay the file and print one line per *suspicion interval*: `suspect_from_ms,suspect_until_ms`. Phi uses the
exponential model `phi = (now - last_arrival) / (mean_gap * ln 10)` from lesson 12.1 with a sliding window of inter-arrival gaps.

**Tasks.**
1. Phase A (quiet): `curl -s -X POST http://127.0.0.1:9203/faults -d '{"latency_ms":5,"jitter_ms":5}'`. Run `hb-probe` for 10
   minutes (quick path: 3 minutes is enough for a first look).
2. Phase B (noisy): while probing continues, at minute 3 switch to `{"latency_ms":20,"jitter_ms":200}`, at minute 6 back to
   phase A values. Record the times of the switches in `/tmp/m09/phases.txt`.
3. Phase C (real failure): at minute 8, `curl -s -X POST http://127.0.0.1:9203/faults -d '{"partition":true}'`, at minute 8
   plus 20 s `curl -s -X DELETE http://127.0.0.1:9203/faults`. Probes during the partition time out; that is the true failure.
4. Replay the file through `hb-detect` with fixed timeouts of 150 ms, 250 ms, 500 ms, 1 s and with phi thresholds 3, 5, 8, 12.
5. For each detector setting, classify each suspicion interval as false positive (a node that was alive, outside phase C) or
   true positive (overlapping phase C), and compute: false positives per hour, and detection time = first suspicion after
   the partition began minus the partition start.
6. Distribution of gaps: `cut -d, -f1 /tmp/m09/hb.csv | awk 'NR>1{print $1-p} {p=$1}' | sdm util histogram -` per phase.
7. Gray failure: stop the partition, then make the application broken but the health endpoint healthy:
   `curl -s -X POST http://127.0.0.1:9201/__admin/config -d '{"healthy":true,"error_rate":1.0}'`. Probe `/health` and also
   `/work?ms=1` for one minute with `hb-probe --target`. Record the status codes of each.

**What to measure.** False positives per hour per detector setting; detection time per setting; gap percentiles (p50,
p99, p999, max) per phase; the status codes of `/health` versus `/work` in task 7.

**Expected observations (hardware-dependent; the shapes matter).**
* Phase A: gaps near 100 ms with p99 under 120 ms; every detector in the grid has 0 false positives except possibly the 150 ms timeout.
* Phase B: with jitter up to 200 ms, the observed gaps stretch to the order of 300 ms in the tail (a late reply followed by an
  on-time one). Fixed timeouts of 150 and 250 ms produce false positives every few seconds to minutes; 500 ms and 1 s produce
  few or none.
* Detection time: fixed timeout `T` detects the partition within about `T` to `T + 100 ms`. Phi with threshold `h` and mean
  gap near 100 ms detects after about `h * 0.1 s * ln 10`: about 0.69 s (h = 3), 1.15 s (h = 5), 1.84 s (h = 8) and
  2.76 s (h = 12). Because the exponential model is pessimistic for bounded jitter, phi is *slower* than a well-tuned
  fixed timeout here; its advantage appears when the jitter level changes and the right fixed value is unknown.
* Task 7: `/health` keeps returning 200 while application traffic fails (if your build also fails `/health`, record that
  and use the `healthy` key to force it). A detector on `/health` stays silent: this is a gray failure.

**Break it.** Task 7 is the break. Add a second break: `{"latency_ms":0,"jitter_ms":0,"bandwidth_kbps":8}` to throttle the
link so that replies arrive in bursts (long gap, then several replies at once). Observe how the phi window mean shrinks
after the burst and how many false positives follow.

**Reflection questions.**
1. What did you give up by choosing a threshold that has 0 false positives in phase B? State it in seconds of unavailability
   per real failure.
2. In a Raft cluster, what is the failure detector, and which of your measured numbers sets the election timeout?
3. How would you make the task 7 probe an end-to-end SLI instead of a liveness check (module 12)?
4. Why does SWIM ask `k` other nodes to probe the suspect, and which fault in this lab would that have filtered out?

**Cleanup.**
```sh
pkill -f 'sdm backend --port 9201'; pkill -f 'sdm proxy --listen :9202'; rm -f /tmp/m09/hb.csv /tmp/m09/phases.txt
```

---

## Lab 8: Record a history, check linearizability, and catch a stale follower read

**Goal.** Build a history recorder and a simple linearizability checker, validate the checker on known-good and known-bad
histories, then use it to prove that a naive replicated register violates linearizability while a single node does not.

**Prerequisites / setup.** The common setup. The history file format and the checker algorithm are specified in
`project.md` ("History format" and "Checker specification"); read those two sections first and implement exactly that
format. You need three services, all written by you to this HTTP contract (any language):

* `register-single --port P`: `PUT /r/{key}` (text body) stores the value and replies `200` after storing; `GET /r/{key}`
  replies `200` with the value or `404`.
* `register-repl --leader-port P --follower-port Q --replicate-to HOST:PORT`: same API on both ports. Writes are accepted
  only on the leader (`P`), applied locally, then *asynchronously* sent to the follower via `POST /apply` on the address
  given by `--replicate-to`; the follower serves `GET` locally. Reads on the leader are served from the leader.
* The replication address goes through a proxy, so lag is controllable:
  ```sh
  sdm proxy --listen :9302 --upstream 127.0.0.1:9301 --admin :9303 &     # follower's /apply is on 9301; leader sends to :9302
  curl -s -X POST http://127.0.0.1:9303/faults -d '{"latency_ms":200}'
  ```

Workload: `sdm gen keys --count 2000 --keyspace 5 --dist uniform --read-ratio 0.5 --seed 81 --no-header --out /tmp/m09/trace.csv`
(columns `ts_offset_ms,op,key`). Your client replays the trace with 4 concurrent clients (row `i` goes to client
`i mod 4`), honoring `ts_offset_ms`; a write row writes the unique value `c<client>-<i>`; a read row reads. Every operation
is recorded per the history format, with timeouts (2 s) recorded as indeterminate and the client switching to a new logical
client id after a timeout. Full path: `--count 100000 --keyspace 50`.

**Tasks.**
1. Checker unit tests (no services). Create the four sample histories from `project.md` ("Checker self-tests") and confirm
   verdicts: `good-1` linearizable, `bad-stale` not, `indet-good` linearizable, `indet-bad` not. Do not continue until all
   four pass.
2. Single register: record a 2,000-operation history against `register-single`; check it. Expected: linearizable.
3. Naive replication, reads on the leader only: record and check. Expected: linearizable.
4. Naive replication with 200 ms replication latency, and clients send reads to the *follower* on odd client ids: record and
   check. Expected: not linearizable; print the counterexample (the key and the operations that could not be ordered).
5. Mutate a good history on purpose: pick one read and change its result to an older value; check. Then pick one write
   and delete it from the file; check. Explain both verdicts.
6. Indeterminate operations: make `register-single` drop 5% of requests after applying them (apply the write, then close
   the connection without replying). Record a history with timeouts. Check it with (a) your real checker, (b) a variant
   that *discards* timed-out writes, (c) a variant that treats timed-out writes as failed (never applied). Report which
   variants wrongly reject a linearizable history.
7. Scale: record 1,000; 10,000 and 100,000 operations and time the checker with memoization on and off. Record the number of
   search states visited.

**What to measure.** Verdict and counterexample for each history; checker runtime and visited states versus history length and
concurrency per key; fraction of follower reads that were stale (a read whose value was older than the latest acked write that
returned before the read began); false rejections in task 6.

**Expected observations.**
* Tasks 1-3: pass. Task 4: fails; roughly (read share on follower) x P(a write to the same key acked within the last 200 ms).
  With 5 keys, 2,000 ops, 4 clients and the trace's `ts_offset_ms` spacing, expect tens to a few hundred stale reads
  out of about 500 follower reads (depends on the arrival rate; re-run with a higher `latency_ms` and watch it rise).
* Task 5: a stale read mutation fails; deleting a write fails if some read observed its value, and passes if no read did.
* Task 6: (a) accepts. (b) wrongly rejects whenever a later read observes a value whose write timed out (the write is
  missing from the model). (c) wrongly rejects for the same reason. Both false rejections appear as soon as there is one
  timed-out write that did take effect and was later read.
* Task 7: with memoization, runtime grows about linearly to a few times linearly in the number of operations for fixed
  concurrency; without it, expect the 10,000-operation history to be far slower or to time out (exponential in the number
  of concurrent operations on a key), which is why you partition by key and memoize.

**Break it.** Raise the replication latency to 2,000 ms and add `jitter_ms` of 1,000, then use `{"drop_rate":0.3}` on the proxy
admin to drop replication connections. Observe that the *violation count* does not decrease when replication is lossy: it
only grows, and the follower may never converge. Then heal (`DELETE /faults`) and check that a final read of each key from
both nodes agrees (eventual convergence is a separate property from linearizability).

**Reflection questions.**
1. Why does task 3 pass even though the follower exists? What would an `R + W > N` argument say about your design?
2. Why must a timed-out write have return time infinity instead of being dropped?
3. Which production systems would you point this checker at first, and what would you need to build into the client?
4. A passing run proves nothing about the cases you did not generate. What would you add to the workload to raise confidence?

**Cleanup.** `pkill -f 'sdm proxy --listen :9302'; pkill -f 'register-'; rm -f /tmp/m09/trace.csv /tmp/m09/*.ndjson`

---

## Tool requests

Capabilities that would make these labs and the project easier. They are listed instead of invented; none is used above.

* `sdm sim raft`: a machine-readable output mode (`--report json`), and an option to enable or disable Pre-Vote and
  CheckQuorum, so Lab 1 can test them separately instead of inferring them from a trace.
* `sdm sim raft`: a `--log-entries-per-sec R` flag and a client-visible read model (stale leader reads) to demonstrate
  linearizability anomalies in the simulator.
* `sdm proxy`: one-directional faults (client to upstream only, or upstream to client only) to produce asymmetric
  partitions in the project, and a single call that applies a fault to several proxies at once (a "link group").
* `sdm proxy`: a scheduled fault plan (`--plan "at=10s,partition;at=20s,heal"`) so nemesis schedules can be reproduced
  from a seed without a controller script.
* `sdm load http`: a mode that records every request and response (invoke time, return time, status, selected response
  fields) as NDJSON, so a history for the Lab 8 and project checkers can be produced by the load generator.
* `sdm load http`: follow redirects (307 to a leader address) with a flag, and per-request unique bodies, so write load
  against a Raft cluster does not need a custom client.
* `sdm util`: a `linearize` subcommand implementing the project's checker, to cross-check learner implementations.
* `sdm util tail-lat`: document whether it reads a path argument or stdin.
* Infra: a `raft-kv` compose stack with three containers and `proxy-*` services wired in the project's topology, and a
  chrony or faketime sidecar for Lab 2 so clock steps can be tested without touching the host.
