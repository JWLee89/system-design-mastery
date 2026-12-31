# Module 09 project: a Raft-replicated key-value store, proven under partitions and crashes

Duration: 6-9 sessions of 2-3 hours. Language: any (the whole project is specified by CLI flags, HTTP, files and shell
commands; nothing requires a particular language, framework or library, except that you may not use an existing Raft
or consensus library for the protocol itself). Read lesson sections 8, 9, 11, 16 first, and do labs 1, 3, 4 and 8 before
starting: Lab 8's checker is the first milestone here.

## 1. Scenario

Your platform team runs a fleet of schedulers, and each needs a tiny, strongly consistent store for leader locks, feature
flags and small configuration documents: a few thousand keys, values up to 1 KiB, modest write rates (hundreds per
second), reads that must never be stale (a scheduler that reads a stale "lease owner" double-runs jobs). Operating etcd
for this is judged too heavy for a pilot, and the team wants to understand what it would be buying. You are to build
the pilot as a 3-node replicated key-value store with Raft and, more importantly, to produce *evidence*: a test harness that
partitions the network, kills and pauses nodes under load, records every operation, and a checker that proves the recorded
history is linearizable (or shows a counterexample). Your design document will be read by the staff engineer who decides
whether the pilot ships. "It passed my tests" is not evidence; "20 seeds of 2 minutes each with leader isolation, kill -9
and SIGSTOP faults produced 0 violations, and the same harness catches this planted bug in N seeds" is.

Rules:
* Implement Raft (election, log replication, persistence, commit rule, ReadIndex or log reads) yourself.
  HTTP, JSON, file and test libraries are allowed. Snapshots, membership change and Pre-Vote are optional (stretch goals).
* The harness may be shell, any language, or a mix. The checker must be your own implementation.
* Fixed ports and the proxy topology in section 5 are part of the contract (the acceptance scripts depend on them).

## 2. Requirements (numbered, each testable)

Interfaces

| ID | Requirement | Verified by |
|---|---|---|
| R1 | A node starts with `kvnode --id N --client-addr HOST:PORT --peer-listen HOST:PORT --peers "1=H:P,2=H:P,3=H:P" --data-dir DIR [--election-timeout-ms MIN-MAX] [--heartbeat-ms N] [--fsync on\|off] [--unsafe-local-reads]` (the command name is yours). `--peers` lists every node including itself; the entry for the node's own id is its own `--peer-listen` address, the others are the addresses it must dial. Defaults: `300-600`, `100`, `on`. | T1 |
| R2 | Client API: `PUT /kv/{key}` (body = value), `GET /kv/{key}`, `DELETE /kv/{key}`, `GET /status`, `GET /metrics`. Keys match `[A-Za-z0-9_.-]{1,64}`; values are at most 1,024 bytes (otherwise `400`). | T1 |
| R3 | Status codes: `200` success (body of `GET` is the value; `PUT` and `DELETE` return `{"index":N}`, the log index of the command); `404` key absent; `307` with `Location: http://<leader client-addr>/kv/<key>` if this node is not the leader and knows one (the client address is advertised by the leader in its heartbeats); `503` with `Retry-After: 1` if there is no known leader, or the node refused the request *before appending anything* (definitely not applied); `504` if the command was appended but not known committed within 2 s (**indeterminate**: it may still commit later). | T1, T4 |
| R4 | `GET /status` returns one line of JSON containing at least `id, role ("leader"\|"follower"\|"candidate"), term, leader_id, commit_index, last_applied, last_log_index`. `GET /kv/{key}?local=1` returns this node's state-machine value for the key with no leadership check (a debug endpoint, used only to compare replicas after healing). `GET /metrics` is Prometheus text and contains `raft_term`, `raft_commit_index`, `raft_elections_total`, `raft_leader_changes_total`. | T1, T8 |

Raft core

| ID | Requirement | Verified by |
|---|---|---|
| R5 | `currentTerm`, `votedFor` and every log entry are durably written (fsync) before the node replies to the RPC or acknowledges the client, when `--fsync on`. State survives `kill -9` and restart from `--data-dir`. | T3 |
| R6 | Election safety: at most one leader per term. A candidate wins only with a majority and only grants votes to candidates whose log is at least as up-to-date (last term, then last index). Election timeouts are re-randomized per round in the configured range. | T2, T8, SQL check S1 |
| R7 | Heartbeats every `--heartbeat-ms`. A follower starts an election after a randomized timeout without a valid heartbeat or a granted vote. A leader that has not heard from a majority within one minimum election timeout steps down (CheckQuorum). | T4 |
| R8 | Log replication with the consistency check (`prevLogIndex`, `prevLogTerm`), truncation of conflicting suffixes, and a per-follower `nextIndex` that backs off on rejection (you may optimize to skip a whole term). | T2, T3 |
| R9 | A new leader appends a no-op entry in its own term; the leader advances `commitIndex` only to indices of its **current term** that are on a majority (previous-term entries commit indirectly). | M3 Figure 8 test, design doc section 8 |
| R10 | The state machine is deterministic, applies committed entries in log order, and never reads wall-clock time or randomness while applying. | design doc |
| R11 | A `PUT`/`DELETE` is acknowledged `200` only after its entry is committed and applied on the leader. | T4, T8 |
| R12 | `GET /kv/{key}` (without `local=1`) is linearizable: served via ReadIndex or through the log (state which in the design doc). A node that is not provably the current leader never answers a `GET` with `200` or `404`. Exception: `--unsafe-local-reads` makes the leader answer from its state machine without a leadership check; it exists so that harness runs can prove the checker catches the resulting bug. | T4, T8, T9 |
| R13 | Client retries are safe: if a request carries `X-Client-Id: <id>` and `X-Seq: <n>`, the cluster applies each `(id, n)` at most once, and a repeat returns the original response (same `index`). The state machine stores the latest `(seq, response)` per client id; a `seq` lower than the latest stored one is never re-applied and is answered `409`. | T6 |
| R14 | Bounded resources: at most 1,024 uncommitted proposals in flight (more are refused with `503`), peer RPCs have a timeout of at most the minimum election timeout, and a blackholed peer never blocks heartbeats to other peers or client handling. | T4, T10 |
| R15 | A node that was down catches up from the leader on restart (log suffix repair) and its `/status` converges to the others' `commit_index` within 5 s of the leader being stable (without snapshots, for logs up to 100,000 entries). | T2 |

Harness and checker

| ID | Requirement | Verified by |
|---|---|---|
| R16 | All peer traffic goes through the addresses in `--peers`; the harness places one `sdm proxy` per directed link between nodes, as specified in section 5. | T4 |
| R17 | The nemesis injects, per seed and reproducibly (same seed gives the same sequence of fault actions): isolate the leader, isolate a random node, `kill -9` a random node and restart it after 1-4 s, `SIGSTOP` the leader for 1-6 s then `SIGCONT`, heal all links. It logs every action with a timestamp. | T8 |
| R18 | The history recorder writes the format of section 6 (one JSON line per operation, monotonic nanosecond timestamps from one process); a timed-out or `504` write is recorded as indeterminate; after any timeout the logical client id is retired and replaced by a new one. | T7, T8, SQL checks H1-H3 |
| R19 | The checker (section 6) exits `0` if every key's history is linearizable, `1` if not (printing the key and a counterexample), `2` on malformed input. It handles 100,000 operations over 500 keys in under 60 s on a laptop. | T7, T10 |
| R20 | After the nemesis stops, the harness heals, waits 10 s, performs a final linearizable read of every key (recorded in the history) and compares replicas using `?local=1` and `sdm util checksum`; all replicas must be identical. | T8 |
| R21 | The harness samples `/status` of every node every 100 ms into a file, loaded into Postgres for the invariant queries of section 8 (T8). | T8, SQL checks S1-S2 |

Non-functional targets are the SLOs of section 4.

## 3. Load profile

Quick path: 5 keys, 5 clients, 2,000-operation histories for correctness (high contention exposes bugs; the checker stays
fast). Full path: 500 keys, 20 clients, 100,000-operation histories, 20 seeds, plus 100,000-entry logs for recovery.
Throughput tests use the 1,000-key Zipfian profile below.

```sh
mkdir -p /tmp/m09p
# one 1 KiB value, used as every PUT body
head -c 1024 /dev/zero | tr '\0' 'x' > /tmp/m09p/value-1k.txt
# key paths (adapt the sed if your generated keys contain characters outside [A-Za-z0-9_.-])
sdm gen keys --count 200000 --keyspace 1000 --dist zipf:1.1 --read-ratio 0.0 --seed 61 --no-header \
  | cut -d, -f3 | sed 's#^#/kv/#' > /tmp/m09p/paths-w.txt
sdm gen keys --count 500000 --keyspace 1000 --dist zipf:1.1 --read-ratio 1.0 --seed 62 --no-header \
  | cut -d, -f3 | sed 's#^#/kv/#' > /tmp/m09p/paths-r.txt

L=$(find_leader)       # see section 5: the leader's node number
# write profile: 200 PUT/s of 1 KiB, 60 s, 5 s warmup, against the leader
sdm load http --url "http://127.0.0.1:$((8100+L))" --method PUT --path-file /tmp/m09p/paths-w.txt \
  --body-file /tmp/m09p/value-1k.txt --rps 200 --duration 60s --warmup 5s --timeout 2s --interval 1s \
  --report json --out /tmp/m09p/w-200.json
# read profile: 1,000 linearizable GET/s
sdm load http --url "http://127.0.0.1:$((8100+L))" --method GET --path-file /tmp/m09p/paths-r.txt \
  --rps 1000 --duration 60s --warmup 5s --timeout 2s --interval 1s --report json --out /tmp/m09p/r-1000.json
# overload probe: ramp writes from 100 to 2,000 PUT/s to find the knee
sdm load http --url "http://127.0.0.1:$((8100+L))" --method PUT --path-file /tmp/m09p/paths-w.txt \
  --body-file /tmp/m09p/value-1k.txt --rps-profile "0s:100,60s:2000" --duration 60s --timeout 2s --interval 1s \
  --concurrency 512 --report json --out /tmp/m09p/w-ramp.json
```

`sdm load` has no client-side redirect handling and does not record histories (see "Tool requests" in `labs.md`), so these
runs target the current leader (re-run `find_leader` before each) and measure performance only. Correctness is measured
with your own history-recording client (R18).

## 4. SLOs

All latencies are measured by `sdm load` (open-loop, from intended send time) on a 3-node cluster on one machine with
`--fsync on`, so they are **hardware-dependent**: first measure your disk with a 4 KiB write plus fsync loop (or
`pg_test_fsync` from the Postgres container) and record the median and p99 fsync latency. If your fsync p99 is above 10
ms, scale the latency SLOs by `(fsync p99 / 10 ms)` and say so in the design doc.

| SLO | Target | Measured by |
|---|---|---|
| S-W | Writes: p99 <= 150 ms and p50 <= 40 ms at 200 PUT/s (1 KiB), error rate (non-2xx) <= 0.1%, in steady state with a stable leader | `w-200.json` (`latency_ms.p99`, `status_counts`) |
| S-R | Linearizable reads: p99 <= 50 ms at 1,000 GET/s, error rate <= 0.1% | `r-1000.json` |
| S-F | Failover: time from `kill -9` of the leader to the first successful write via any node: p50 <= 1.5 s, p99 <= 3 s, over 20 trials (election timeout 300-600 ms) | T2 |
| S-C | Correctness: 0 linearizability violations, 0 acknowledged writes lost, 0 terms with two leaders, over 20 seeds of a 120 s nemesis run | T8 |
| S-V | Convergence: replicas identical (R20) within 10 s of the last heal in every seed | T8 |
| S-D | Detection power: the planted `--unsafe-local-reads` bug is reported as non-linearizable in at least 1 of 20 seeds (target: at least 10 of 20) | T9 |
| S-K | Checker: 100,000 operations over 500 keys in under 60 s | T10 |
| S-O | Overload: at 2,000 PUT/s the cluster sheds load (`503`/`504`) without crashing, memory stays bounded, and after the load ends the cluster serves writes within 5 s | ramp test |

## 5. Topology, ports and helpers

Three nodes (the harness generalizes to five by setting `N=5`). Port map, with `i` and `j` node numbers:

| Purpose | Port |
|---|---|
| Node `i` client API | `8100 + i` (8101-8103) |
| Node `i` peer listener | `9100 + i` (9101-9103) |
| Proxy for the directed link `i -> j` (what node `i` dials to reach `j`): listen | `12000 + 10*i + j` (12012, 12013, 12021, 12023, 12031, 12032) |
| Same proxy, admin | `13000 + 10*i + j` |

Node `i`'s `--peers` entry for itself is `127.0.0.1:(9100+i)`; its entry for `j` is `127.0.0.1:(12000+10*i+j)`; the
proxy for `i -> j` forwards to `127.0.0.1:(9100+j)`. A partition that isolates node `n` sets `{"partition":true}` on every
directed link with `n` at either end. Save as `harness/env.sh` and `source` it:

```sh
export PATH="$PWD/tools/target/release:$PATH"
N=${N:-3}
KV=${KV:?set KV to your node command, e.g. KV=./kvnode}
D=/tmp/m09p; mkdir -p $D
cport() { echo $((8100+$1)); }          pport() { echo $((9100+$1)); }
lport() { echo $((12000+10*$1+$2)); }   aport() { echo $((13000+10*$1+$2)); }
now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time*1000'; }

start_links() {
  for i in $(seq 1 $N); do for j in $(seq 1 $N); do [ $i = $j ] && continue
    sdm proxy --listen :$(lport $i $j) --upstream 127.0.0.1:$(pport $j) --admin :$(aport $i $j) >/dev/null 2>&1 &
    echo $! > $D/proxy-$i-$j.pid
  done; done
}
peers_for() { i=$1; s=""; for j in $(seq 1 $N); do
  if [ $j = $i ]; then a=127.0.0.1:$(pport $j); else a=127.0.0.1:$(lport $i $j); fi
  s="$s${s:+,}$j=$a"; done; echo "$s"; }
start_node() { i=$1; shift
  $KV --id $i --client-addr 127.0.0.1:$(cport $i) --peer-listen 127.0.0.1:$(pport $i) \
      --peers "$(peers_for $i)" --data-dir $D/n$i "$@" >> $D/n$i.log 2>&1 &
  echo $! > $D/n$i.pid; }
kill_node()  { kill -9 "$(cat $D/n$1.pid)" 2>/dev/null; }
pause_node() { kill -STOP "$(cat $D/n$1.pid)"; }
resume_node(){ kill -CONT "$(cat $D/n$1.pid)"; }
status() { curl -s --max-time 1 http://127.0.0.1:$(cport $1)/status; }
find_leader() {   # the node reporting role leader with the highest term (a deposed leader may still say leader)
  best=""; bt=-1
  for i in $(seq 1 $N); do s=$(status $i) || continue
    echo "$s" | grep -q '"role":"leader"' || continue
    t=$(echo "$s" | sed -n 's/.*"term":\([0-9]*\).*/\1/p'); [ "${t:-0}" -gt "$bt" ] && { bt=$t; best=$i; }
  done; [ -n "$best" ] && echo "$best"; }
wait_leader() { for _ in $(seq 1 100); do l=$(find_leader) && [ -n "$l" ] && { echo $l; return 0; }; sleep 0.1; done; return 1; }
put() { curl -sL --max-time 3 -o /dev/null -w '%{http_code}' -X PUT --data-binary "$3" "http://127.0.0.1:$(cport $1)/kv/$2"; }
get() { curl -sL --max-time 3 -w '\n%{http_code}' "http://127.0.0.1:$(cport $1)/kv/$2$3"; }
set_fault()  { curl -s -X POST "http://127.0.0.1:$(aport $1 $2)/faults" -d "$3" >/dev/null; }
clear_fault(){ curl -s -X DELETE "http://127.0.0.1:$(aport $1 $2)/faults" >/dev/null; }
isolate() { n=$1; for i in $(seq 1 $N); do for j in $(seq 1 $N); do [ $i = $j ] && continue
  [ $i = $n ] || [ $j = $n ] && set_fault $i $j '{"partition":true}'; done; done; }
heal()    { for i in $(seq 1 $N); do for j in $(seq 1 $N); do [ $i = $j ] || clear_fault $i $j; done; done; }
cluster_up() { rm -rf $D/n? ; start_links; for i in $(seq 1 $N); do start_node $i "$@"; done; sdm util wait-http http://127.0.0.1:8101/status --timeout 30s; wait_leader; }
cluster_down() { for i in $(seq 1 $N); do kill_node $i; for j in $(seq 1 $N); do [ $i = $j ] || kill "$(cat $D/proxy-$i-$j.pid)" 2>/dev/null; done; done; }
```

## 6. History format and checker specification

**History format** (file `history.ndjson`, one JSON object per line, one line per operation, any order):

```json
{"id":17,"client":3,"op":"write","key":"k2","value":"c3-9","invoke_ns":182000000,"return_ns":191500000,"outcome":"ok","result":null}
{"id":18,"client":4,"op":"read","key":"k2","value":null,"invoke_ns":190000000,"return_ns":193000000,"outcome":"ok","result":"c3-9"}
{"id":19,"client":5,"op":"write","key":"k1","value":"c5-2","invoke_ns":200000000,"return_ns":null,"outcome":"timeout","result":null}
```

* `op` is `write` or `read` (a `DELETE` is a write of the special value `null`; keep it out of the first version of your
  checker). `value` is the written value (string) for writes, `null` for reads. `result` is the value read (string), or `null`
  if the key was absent (`404`), for reads that completed.
* `outcome`: `ok` (got a definitive answer: `200`, `404`), `fail` (definitely not applied: a final `503`, or connection refused before any bytes were sent; a `307` is not an outcome,
  follow it and the logical operation continues), `timeout`
  (indeterminate: `504`, client timeout, reset after sending, anything where the request might have been applied).
  `return_ns` is `null` for `timeout`.
* Timestamps come from one monotonic clock in the harness process (all clients are threads/tasks in that process), so the
  checker never compares clocks across machines. `invoke_ns` is taken before the first request is sent; `return_ns` after the
  final response is received.
* Each logical client has at most one operation outstanding. After a `timeout`, retire the client id and continue under a new
  id (that old operation might still complete later, so it can never be "followed by" the old client's next op).

**Checker specification** (the Wing-Gong search with memoization, per lesson 11.3). For each key independently
(linearizability is local):

1. Drop `outcome = fail` operations (no effect) and drop `read` operations with `outcome = timeout` (no effect on state, no
   information). Keep `write` operations with `outcome = timeout` and set their return time to `+infinity`.
2. Model (a register): state starts as `null` (absent); `write(v)` sets the state to `v`; a `read` is legal in a state `s` iff
   `result == s`.
3. Search. `lin` is the set of operations already placed in the linear order; `state` is the register's value:

```
search(lin, state):
    if every operation with a finite return time is in lin: return LINEARIZABLE
    if (lin, state) in cache: return fail            # memoization (Lowe)
    m = min(return time of ops not in lin)           # +inf for indeterminate writes
    for each op not in lin with op.invoke <= m:      # "minimal": nothing unplaced returned before it started
        if model.legal(state, op):
            if search(lin + {op}, model.apply(state, op)) == LINEARIZABLE: return LINEARIZABLE
    cache.add((lin, state))
    return fail
```

   An unplaced indeterminate write may remain unplaced forever (it never took effect) or be placed anywhere after its
   invocation (it took effect at some point): that is why it is excluded from the success condition and why its
   return time is `+infinity`.
4. Output on failure: the key, and the deepest `lin` set reached (the longest prefix you could linearize) plus the unplaced
   operations that could not be added, each printed with client, invoke, return, op and value, so a human can see *why* (for
   example "read returned 1 but every write ordered before it had been overwritten by a write that returned earlier").
5. Complexity: the problem is NP-complete in general; the cache makes it fast for tests with bounded concurrency per key.
   Report, per run, the number of search states visited per key (you will use it in Lab 8 and in T10).

**Checker self-tests** (`checker/selftest/*.ndjson`, key `k`, timestamps in arbitrary integer units; the four files and
verdicts are part of the acceptance tests):

`good-1.ndjson` (linearizable: `r1` may be placed between `w1` and `w2` because `w2` overlaps it):
```json
{"id":1,"client":1,"op":"write","key":"k","value":"1","invoke_ns":0,"return_ns":10,"outcome":"ok","result":null}
{"id":2,"client":2,"op":"write","key":"k","value":"2","invoke_ns":5,"return_ns":30,"outcome":"ok","result":null}
{"id":3,"client":3,"op":"read","key":"k","value":null,"invoke_ns":12,"return_ns":15,"outcome":"ok","result":"1"}
{"id":4,"client":3,"op":"read","key":"k","value":null,"invoke_ns":40,"return_ns":50,"outcome":"ok","result":"2"}
```
`bad-stale.ndjson` (not linearizable: `w1` returned before `w2` began, `w2` returned before the read began, yet the read
returned 1):
```json
{"id":1,"client":1,"op":"write","key":"k","value":"1","invoke_ns":0,"return_ns":10,"outcome":"ok","result":null}
{"id":2,"client":2,"op":"write","key":"k","value":"2","invoke_ns":20,"return_ns":30,"outcome":"ok","result":null}
{"id":3,"client":3,"op":"read","key":"k","value":null,"invoke_ns":40,"return_ns":50,"outcome":"ok","result":"1"}
```
`indet-good.ndjson` (linearizable: the timed-out write of 3 took effect before the read):
```json
{"id":1,"client":1,"op":"write","key":"k","value":"1","invoke_ns":0,"return_ns":10,"outcome":"ok","result":null}
{"id":2,"client":2,"op":"write","key":"k","value":"3","invoke_ns":20,"return_ns":null,"outcome":"timeout","result":null}
{"id":3,"client":3,"op":"read","key":"k","value":null,"invoke_ns":100,"return_ns":110,"outcome":"ok","result":"3"}
```
`indet-bad.ndjson` (not linearizable: after a read saw 3, a later read saw 1, and nothing could have written 1 again):
the three lines of `indet-good.ndjson` plus
```json
{"id":4,"client":3,"op":"read","key":"k","value":null,"invoke_ns":120,"return_ns":130,"outcome":"ok","result":"1"}
```
Expected: `./check good-1.ndjson` and `indet-good.ndjson` exit 0; `bad-stale.ndjson` and `indet-bad.ndjson` exit 1. Your
own additional tests should include: a read of an absent key before any write (legal), concurrent writes where either
order is legal, and a history with 40 concurrent reads on one key to confirm the memoization (without the cache it
explodes).

## 7. Milestones

Each milestone is a session or two. Keep the harness green at every step: a regression in an earlier test blocks the next milestone.

| # | Milestone | Done when |
|---|---|---|
| M0 | Checker and recorder first. Implement the history format, the checker, and a recorder client against a trivial single-process in-memory register service of your own. Draft design doc sections 2 (Requirements) and 3 (Estimation). | T7 passes (all four self-tests); a 2,000-op history from 5 clients against your single-process service checks linearizable; if you add a deliberate stale-read mode to the service, the checker rejects it |
| M1 | Single-node durable KV. HTTP API (R2-R4, no replication), write-ahead log with fsync, restart recovery. | T1 passes with `N=1`; T3 passes with `N=1` (kill -9 then restart, nothing lost); `GET` of a never-written key returns 404 |
| M2 | Leader election, three nodes. Persistent term/vote, randomized timeouts, `/status`, heartbeats; no log yet. Harness env.sh and proxy links. | `wait_leader` succeeds within 5 s on every one of 20 cluster starts; S1 SQL (one leader per term) returns zero rows after 20 `kill -9` leader cycles; the node that was killed rejoins as follower |
| M3 | Log replication and commit. AppendEntries with consistency check, conflict truncation, no-op at term start, commit rule, apply loop, writes through the leader with `307` redirects. | T1, T2 and T3 pass with `N=3`; replicas converge (R15); the Figure 8 scenario is reproduced as a unit or scripted test and passes |
| M4 | Linearizable reads, dedup and failure semantics. ReadIndex (or log reads), `503` vs `504` semantics, client sessions (R13), CheckQuorum, bounded in-flight (R14). | T4, T5 and T6 pass; `GET` served by an isolated old leader never returns `200` |
| M5 | Nemesis and soak. All fault actions of R17, status sampling (R21), final convergence (R20), reproducibility of schedules. | T8 passes for seeds 1-5 (120 s each); `--unsafe-local-reads` is caught (T9) in at least one seed; you wrote a postmortem (`templates/postmortem.md`) for the first real bug the checker found in *your* implementation (every real implementation has one) |
| M6 | Performance, overload, scale of evidence. Run the load profiles, 20 seeds, 100,000-op histories, the failover trials. Fix the top bottleneck you find. | All SLOs of section 4 met or each miss explained with data; T8 passes for seeds 1-20; T10 passes |
| M7 | Design document and review. Complete every section; run `templates/review-checklist.md` on it; add at least two ADRs (`templates/adr.md`): for example "ReadIndex vs log reads" and "error-code semantics for indeterminate writes". | the design-doc gate at the end of section 8 passes on a clean clone; the doc cites the command, seed and result for each number |

## 8. Acceptance tests

Put these in `accept/` and run them from the repository root after `source harness/env.sh`. Each prints `PASS` or `FAIL <why>`
and returns non-zero on failure. They are written against the interfaces above, not against your implementation.

**T1 Smoke and API shape** (`N=3`):

```sh
cluster_up || { echo "FAIL no leader in 10 s"; exit 1; }
L=$(find_leader); F=$(( L % N + 1 ))
[ "$(put $L a hello)" = 200 ]                                   || echo "FAIL put"
out=$(get $L a); [ "$(echo "$out" | head -1)" = hello ]         || echo "FAIL get"
[ "$(echo "$out" | tail -1)" = 200 ]                            || echo "FAIL get status"
[ "$(get $L never-written | tail -1)" = 404 ]                   || echo "FAIL 404"
# follower must redirect, not serve
curl -s -o /dev/null -w '%{http_code} %{redirect_url}\n' -X PUT -d x "http://127.0.0.1:$(cport $F)/kv/a"   # expect: 307 http://127.0.0.1:81xx/kv/a
curl -s "http://127.0.0.1:$(cport $L)/status"                   # expect fields id, role, term, leader_id, commit_index, ...
[ "$(curl -s -o /dev/null -w '%{http_code}' -X PUT --data-binary "$(head -c 2000 /dev/zero | tr '\0' x)" http://127.0.0.1:$(cport $L)/kv/big)" = 400 ] || echo "FAIL oversize"
cluster_down
```

**T2 Failover and rejoin** (20 trials; records S-F):

```sh
cluster_up
for t in $(seq 1 20); do
  L=$(wait_leader); for k in $(seq 1 20); do put $L "t$t-$k" "v$k" >/dev/null; done
  t0=$(now_ms); kill_node $L
  other=$(( L % N + 1 ))
  until [ "$(put $other probe-$t x)" = 200 ]; do sleep 0.05; done
  echo "trial $t failover_ms=$(( $(now_ms) - t0 ))"
  start_node $L; sleep 3
  # restarted node's commit_index must catch up within 5 s
  for _ in $(seq 1 50); do
    ci=$(status $L | sed -n 's/.*"commit_index":\([0-9]*\).*/\1/p'); li=$(status $(wait_leader) | sed -n 's/.*"commit_index":\([0-9]*\).*/\1/p')
    [ "$ci" = "$li" ] && break; sleep 0.1; done
  [ "$ci" = "$li" ] || echo "FAIL trial $t rejoin did not catch up ($ci vs $li)"
done | tee $D/failover.txt
awk '/failover_ms/{split($3,a,"=");print a[2]}' $D/failover.txt | sdm util histogram -      # p50/p99 against S-F
cluster_down
```

**T3 Durability across crash of all nodes**:

```sh
cluster_up; L=$(wait_leader)
: > $D/expected.csv
for k in $(seq 1 1000); do [ "$(put $L key$k val$k)" = 200 ] && echo "key$k,val$k" >> $D/expected.csv; done
wc -l $D/expected.csv                                    # expect 1000 acknowledged writes
for i in $(seq 1 $N); do kill_node $i; done; sleep 1
for i in $(seq 1 $N); do start_node $i; done; L=$(wait_leader)
: > $D/actual.csv
for k in $(seq 1 1000); do echo "key$k,$(get $L key$k | head -1)" >> $D/actual.csv; done
sdm util checksum $D/expected.csv; sdm util checksum $D/actual.csv     # must be equal
cluster_down
```
Also run it with the delete of every `n?` directory *except one* to demonstrate that two of three nodes' loss is survivable
and that losing a majority of disks is not (describe what you observe in the failure analysis).

**T4 Partition of the leader (the safety test)**:

```sh
cluster_up; L=$(wait_leader); put $L x before >/dev/null
isolate $L; sleep 0.2
# 1. the isolated old leader must not acknowledge writes or serve reads
curl -s -m 3 -o /dev/null -w 'old-leader PUT: %{http_code}\n' -X PUT -d stale "http://127.0.0.1:$(cport $L)/kv/x"   # expect 503 or 504 (or timeout: 000), never 200
curl -s -m 3 -w '\nold-leader GET: %{http_code}\n' "http://127.0.0.1:$(cport $L)/kv/x"                                  # never 200 or 404 while isolated beyond one election timeout
# 2. the majority elects a new leader and keeps serving
others=$(seq 1 $N | grep -v "^$L$"); NL=""
for _ in $(seq 1 60); do for i in $others; do status $i | grep -q '"role":"leader"' && NL=$i; done; [ -n "$NL" ] && break; sleep 0.1; done
[ -n "$NL" ] || echo "FAIL no new leader in 6 s"
[ "$(put $NL x after)" = 200 ] || echo "FAIL write on majority side"
# 3. heal: the old leader steps down; its uncommitted writes are gone; value is 'after'
heal; sleep 3
[ "$(get $L x | head -1)" = after ] || echo "FAIL old leader serves stale/lost value"
status $L | grep -q '"role":"follower"' || echo "FAIL old leader did not step down"
cluster_down
```
Repeat step 1 with an isolated *follower* (no leader change; no impact on writes) and with 2 of 3 nodes isolated from each
other (no leader can commit; writes return `503`/`504`; reads never return `200`).

**T5 No quorum**: kill two of three nodes; for 10 s every `PUT` and `GET` to the survivor returns non-2xx (and non-404)
within 3 s each; restart one node; within 5 s writes succeed again. Log what the survivor reports in `/status` meanwhile.

**T6 Duplicate suppression**:

```sh
cluster_up; L=$(wait_leader)
for n in 1 2 3; do
  curl -s -X PUT -H 'X-Client-Id: cA' -H 'X-Seq: 1' -d once "http://127.0.0.1:$(cport $L)/kv/dup"; echo
done                                          # the three responses must be identical (same index)
status $L                                     # compare last_log_index with its value before the loop: it must have grown by exactly 1, not 3
put_idx() { curl -s -X PUT -H 'X-Client-Id: cA' -H "X-Seq: $1" -d "$2" "http://127.0.0.1:$(cport $L)/kv/dup"; }
put_idx 2 two; put_idx 1 once   # replaying seq 1 after seq 2 must answer 409 and must not roll the key back to 'once'
get $L dup | head -1                          # expect: two
cluster_down
```

**T7 Checker self-tests**: write the four files from section 6 and run `check <file>`; assert exit codes 0, 1, 0, 1. Then
`check` on a file containing a malformed line must exit 2.

**T8 Nemesis soak** (the main test). `harness/soak.sh SEED DURATION` does all of the following, with all randomness
derived from `SEED`:
1. `cluster_up`; start a status sampler that appends `ts_ms,node,role,term,commit_index` every 100 ms to `$D/status-SEED.csv`.
2. Start 5 client workers (quick path; 20 for the full path), each a loop of: pick one of 5 keys (500 for full path) uniformly;
   with probability 1/2 a `PUT` of a unique value `c<client>-<seq>` (sent with `X-Client-Id`/`X-Seq` and retried
   *with the same seq* up to 3 times on `503`), otherwise a `GET`; target a random node and follow `307`s manually or
   with `-L`; record the operation in `$D/history-SEED.ndjson` (R18). Per-operation timeout 2 s.
3. Run the nemesis for `DURATION` (R17), logging to `$D/nemesis-SEED.log`.
4. Stop faults: `heal`, restart killed nodes, `SIGCONT` paused nodes, wait 10 s, do one final linearizable `GET` of every key
   (recorded), and dump each node's `?local=1` values to `$D/dump-SEED-<i>.csv`.
5. Assert: `check $D/history-SEED.ndjson` exits 0; `sdm util checksum` of the three dumps are equal (R20); the SQL
   checks below return zero rows. Print the number of operations by outcome and the number of nemesis actions by kind.

```sh
for s in $(seq 1 20); do harness/soak.sh $s 120s || echo "SEED $s FAILED"; done
```

SQL checks (Postgres 16; `source` the Lab 1-3 `pq` helper from `labs.md`, using `infra/compose/postgres.yml`):

```sh
docker compose -f infra/compose/postgres.yml up -d
pq <<'SQL'
DROP TABLE IF EXISTS status_samples, raw_hist CASCADE;
CREATE TABLE status_samples (ts_ms bigint, node int, role text, term bigint, commit_index bigint);
CREATE TABLE raw_hist (doc jsonb NOT NULL);
CREATE VIEW hist AS SELECT (doc->>'id')::bigint AS id, (doc->>'client')::int AS client, doc->>'op' AS op,
  doc->>'key' AS key, doc->>'value' AS value, (doc->>'invoke_ns')::bigint AS invoke_ns,
  (doc->>'return_ns')::bigint AS return_ns, doc->>'outcome' AS outcome, doc->>'result' AS result FROM raw_hist;
SQL
pq -c "\copy status_samples FROM STDIN WITH (FORMAT csv)" < $D/status-7.csv
pq -c "\copy raw_hist(doc) FROM STDIN" < $D/history-7.ndjson        # values avoid backslashes, so text-format COPY is safe
```

```sql
-- S1: at most one leader per term. Expect zero rows.
SELECT term, count(DISTINCT node) AS leaders FROM status_samples
WHERE role = 'leader' GROUP BY term HAVING count(DISTINCT node) > 1;

-- S2: a node's term never decreases (commit_index may reset to 0 after a restart, so it is not checked). Expect 0.
SELECT count(*) AS term_regressions FROM (
  SELECT term, lag(term) OVER (PARTITION BY node ORDER BY ts_ms) AS prev_term FROM status_samples) s
WHERE term < prev_term;

-- H1: no operation returns before it was invoked. Expect 0.
SELECT count(*) FROM hist WHERE return_ns IS NOT NULL AND return_ns < invoke_ns;

-- H2: each logical client has at most one outstanding operation. Expect 0.
SELECT count(*) FROM (
  SELECT invoke_ns, lag(return_ns) OVER (PARTITION BY client ORDER BY invoke_ns) AS prev_ret FROM hist) s
WHERE prev_ret IS NOT NULL AND invoke_ns < prev_ret;

-- H3: outcome mix and latency by outcome (look at it; indeterminate writes should be a small fraction).
SELECT outcome, op, count(*) AS n,
       round((percentile_cont(0.99) WITHIN GROUP (ORDER BY (return_ns - invoke_ns) / 1e6))::numeric, 1) AS p99_ms
FROM hist WHERE return_ns IS NOT NULL GROUP BY outcome, op ORDER BY outcome, op;

-- H4: every value ever read was written by some write (no invented values). Expect 0 rows.
SELECT r.id, r.key, r.result FROM hist r
WHERE r.op = 'read' AND r.outcome = 'ok' AND r.result IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM hist w WHERE w.op = 'write' AND w.key = r.key AND w.value = r.result);
```

**T9 Planted bug is caught.** Start the cluster with `start_node i --unsafe-local-reads` for all nodes, run T8 seeds 1-20
with only the "isolate the leader" and "pause the leader" actions enabled and at least 2 clients issuing reads to
the isolated old leader. Require the checker to exit 1 for at least one seed (S-D: at least 10 of 20 is the goal) and to print a
counterexample you can explain in a paragraph. This test proves the harness can fail. If it never fails, your nemesis
or your checker is broken, not your Raft.

**T10 Performance and checker scale**: run the load profiles of section 3 and read the JSON reports (with `jq` or any
JSON tool): `latency_ms.p50`, `latency_ms.p99`, `status_counts`, `achieved_rps`. Compare to section 4. Time the checker on a
generated 100,000-op, 500-key history (the full-path T8 output, or a synthetic one from your own generator built from
`sdm gen keys --count 100000 --keyspace 500 --dist uniform --read-ratio 0.5 --seed 63`) against S-K. Run the overload
ramp and watch per-interval `status_counts` for 503/504 (load shedding) and `docker stats`-style RSS (`ps -o rss= -p <pid>`)
of the leader for memory growth.

**Design-doc gate (M7).** Run `grep -n '^## ' design.md` and confirm the 11 headings of section 10 in order; every number in
sections 3 and 9 has a derivation or a cited measurement; the failure-analysis table has at least 12 rows, each marked
tested (with the test ID and seed) or paper-only.

## 9. Stretch goals

1. **Snapshots** (lesson 8.2): `InstallSnapshot` in chunks, log compaction at a threshold, restart time with a 1M-entry history
   (about 1.1 GB of log at 1.1 KB per entry) before and after; add a crash *during* snapshotting to the nemesis.
2. **Pre-Vote** and measure the term inflation of an isolated follower with and without it (compare `raft_term` after a 60 s
   isolation).
3. **Membership change**: add a fifth node as a non-voting learner, promote it, remove one (single-server changes);
   run the soak while changing membership; document the Ongaro 2015 bug and your guard.
4. **Compare-and-set** (`PUT ?if-value=V`) and extend the checker model; show that a lost-update bug is detected.
5. **Lease reads**: serve reads without a heartbeat round while the lease is valid; add a clock-skew nemesis (your own
   monotonic-rate fudge factor injected in one node) and show the checker finds the stale read when the skew exceeds the
   drift bound. Compare p99 read latency to ReadIndex.
6. **Deterministic simulation**: run your Raft core under a simulated network and clock driven by a seed (as in
   `sdm sim raft`), find a bug in minutes that the soak found in hours, and reproduce it by seed.
7. **Asymmetric partitions** (needs the one-directional proxy fault listed under "Tool requests" in `labs.md`: emulate it today
   by blackholing only the proxies for `i -> j` and leaving `j -> i` open) and show what CheckQuorum does when a leader can send
   but not receive.
8. **Faster checker**: P-compositionality or partitioning by time windows; report the speedup on the 100,000-op history.
9. **Observability**: scrape `/metrics` into Prometheus (`infra/compose/observability.yml`, port 9090) and build a Grafana
   panel of term, leader changes and commit lag; alert on "no leader for > 3 s".
10. **Five nodes**: `N=5` for all tests; add a 2-node minority partition and a leader-plus-follower partition; show the
    availability difference (lesson 7).

## 10. Deliverables

Repository layout:

```
raft-kv/
  kv/               node source, build and run instructions (README.md)
  checker/          checker source, selftest/*.ndjson, README.md (usage, exit codes)
  harness/          env.sh, soak.sh, nemesis, status sampler, recorder client
  accept/           T1..T10 scripts
  results/          soak summary table (seed, ops by outcome, nemesis actions, verdict), failover.txt, load JSON reports,
                    one counterexample from T9 (and the history that produced it)
  docs/design.md    the design document
  docs/adr/         at least two ADRs
  docs/postmortem-<bug>.md    for the first real bug the checker found
  docs/runbook.md   (templates/runbook.md): no leader, node won't rejoin, disk full, how to read /status
```

**Design document** (`docs/design.md`, from `templates/design-doc.md`; keep all 11 headings in order and fill each as
shown):

| Heading | What goes in it for this project |
|---|---|
| 1. Summary | What you built, the consistency guarantee (linearizable single-key), the headline result of the soak (seeds, hours of fault time, violations) |
| 2. Requirements | R1-R21 mapped to FR/NFR IDs; the SLOs verbatim; non-goals (multi-key transactions, dynamic membership unless stretch, security, performance beyond the SLOs) |
| 3. Estimation | Write rate and entry size (about 1,120 bytes with header) to log growth per day and when snapshots become necessary; election timeout vs measured RTT and fsync; expected commit latency from your fsync and RTT measurements (lesson 8.2 performance model); memory for state (1,000 keys x 1 KiB); quorum availability for N = 3 and 5 at the node availability you assume (lesson 7); sensitivity: which assumption, if 3x wrong, changes the design |
| 4. API | The client API with curl examples, the status code table (`503` vs `504` and why), headers for dedup, which calls are safe to retry |
| 5. Data model | Log entry layout, on-disk files (WAL framing, term/vote file, atomic rename discipline), state machine map, session table, access patterns |
| 6. Architecture | Component diagram (client, node roles, proxy links), sequence diagrams for write, linearizable read and election, threading/async model |
| 7. Trade-offs considered | At least three: ReadIndex vs log reads vs lease reads; fsync policy and batching (group commit); 503/504 semantics and the client contract; election timeout choice; per-op vs batched AppendEntries |
| 8. Failure analysis | Table of at least 12 failures: leader crash, follower crash, leader pause beyond election timeout, symmetric and asymmetric partitions, minority isolated, no quorum, slow disk, disk full, corrupted log tail (torn write), duplicate/reordered/delayed RPCs, clock step (and why it cannot hurt safety here), restart with stale disk, client retry after timeout; each with detection, blast radius, user impact, mitigation, and which test (T-id, seed) covered it |
| 9. Capacity plan | Measured throughput and latency from T10 vs predictions; first bottleneck and what it would be at 10x; log and disk growth; headroom for N+1 |
| 10. Rollout | How a pilot would ship: shadow with the existing config source, canary clients, health and SLO alerts, rollback; upgrade path for the on-disk format |
| 11. Open questions | What you did not test (power loss with disk write cache, byzantine faults, long GC-like pauses beyond the soak's 6 s), and what would test it |
| Appendix | Every experiment: command with seed, raw numbers, conclusion; checker self-test output; the T9 counterexample explained |

## 11. Grading rubric

Score each criterion 0-3 (0 missing, 1 partial, 2 solid, 3 excellent). 27 points. Pass: 18, with no criterion at 0 and
criteria C1, C4 and C6 at 2 or better. Strong: 23 or more.

| # | Criterion | 1 (partial) | 2 (solid) | 3 (excellent) |
|---|---|---|---|---|
| C1 | Election and term safety | Elects a leader in the happy path; occasional two leaders in one term or term regressions | S1 and S2 clean over all soak seeds; durable term and vote; log up-to-date check; randomized timeouts | Also CheckQuorum (and Pre-Vote or a written reason for omitting it); demonstrates with data that the old leader steps down within one election timeout of isolation |
| C2 | Log replication and commit rule | Replicates in the happy path; fails after a leader change | Consistency check, truncation, no-op at term start, current-term commit rule; replicas converge in every seed | Reproduces Figure 8 in a test, shows the test fails when the current-term check is removed, and documents the fix |
| C3 | Durability and recovery | Restarts a single node | T3 passes; torn-write-safe WAL framing or checksum; restart catches up | Group commit measured; crash-in-the-middle test (kill during append) in the nemesis; documents the disk-cache caveat |
| C4 | Linearizable reads and client semantics | Reads from the leader without confirmation | ReadIndex or log reads; `503`/`504` semantics exact; dedup works under retries; T4 and T6 pass | Also shows `--unsafe-local-reads` is caught (T9) and explains the counterexample step by step; documents lease-read assumptions |
| C5 | Harness quality | Manual partitions | Scripted nemesis (all R17 actions), seed-reproducible, status sampling, final convergence check | Schedules are replayable from the log; faults cover asymmetric partitions or pauses beyond election timeout; per-seed summary table; harness runs unattended for an hour |
| C6 | Checker correctness | Passes some self-tests | All four self-tests; handles indeterminate writes as `+infinity`; per-key; memoization; useful counterexample | Handles 100,000 ops over 500 keys under 60 s; reports search-state counts; extra tests (absent-key reads, concurrent writes, 40 concurrent reads); explains false-positive risks of dropping timeouts |
| C7 | Evidence and failure analysis | A few runs | 20 seeds with results table; failure table with at least 12 rows, mostly tested | Every number traced to a command and seed; postmortem for a real bug found by the checker; paper-only items clearly labeled with how to test them |
| C8 | Performance and operations | Runs, no measurements | SLOs measured with `sdm load`, misses explained; `/status` and `/metrics` useful; runbook | Bottleneck identified with data (fsync, serialization, locks), one fix measured before/after; overload behavior (S-O) shown; Prometheus dashboards |
| C9 | Design document | Sections present, thin | All 11 headings, estimates derived, trade-offs with alternatives and "revisit if" | Reads like a decision document a staff engineer would approve: sensitivity analysis, explicit assumptions, honest open questions, two ADRs, no unsupported claims |
