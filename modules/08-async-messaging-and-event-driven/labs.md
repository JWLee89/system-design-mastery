# Module 08 labs: Asynchronous processing, messaging and event-driven design

Twelve labs. Labs 1-5 build the quantitative intuition (queue math, throughput, partitions, groups, lag). Labs 6-9 are about correctness (duplicates, retries, poison messages, the dual write and the outbox). Labs 10-12 cover work queues in Postgres, sagas under injected faults, and replay plus schema evolution. They feed directly into `project.md`.

Every lab has a **falsifiable expectation** (write your prediction down before you run) and a **Break it** step. Numbers marked "hardware-dependent" move with your CPU, Docker VM size and disk; check the shape and ratios, and record your exact values. Keep a lab notebook (one markdown file per lab): date, git SHA, commands, seeds, raw numbers, verdict.

**Language policy.** Whenever you must write a program you can use any language. The lab specifies behaviour through HTTP, SQL, CLI flags, files and metrics, plus acceptance checks. Nothing requires a particular language or framework. The broker is Redpanda (Kafka API); any Kafka-protocol client library works.

---

## 0. Common setup (do once)

```sh
# From the repo root.
cd tools && cargo build --release && cd ..
export PATH="$PWD/tools/target/release:$PATH"
sdm --help

# Stacks used in this module (start only what a lab needs).
docker compose -f infra/compose/kafka.yml up -d          # Redpanda :9092, console :8082
docker compose -f infra/compose/postgres.yml up -d       # Postgres 16 :5432 (user app, password app, db app)
docker compose -f infra/compose/observability.yml up -d  # optional: Prometheus :9090, Grafana :3000

# Helpers (shell functions; put them in a file and `source` it in each terminal).
PSQL() { docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }
RPK()  { docker compose -f infra/compose/kafka.yml exec -T redpanda rpk "$@"; }
cfg()  { curl -fsS -X POST "http://localhost:$1/__admin/config" -H 'Content-Type: application/json' -d "$2"; echo; }
stats(){ curl -fsS "http://localhost:$1/__admin/stats"; echo; }
```

Notes that apply to every lab:

* `rpk` flags differ a little between Redpanda versions (the stack pins v24.1.7). Run `RPK topic produce --help` and `RPK group --help` once and adapt names; the lab states the intent of each flag.
* Clients running on the host connect to `localhost:9092`. `RPK` runs inside the container and connects to the in-container broker; this is fine for tools but means `RPK`-based throughput numbers include a `docker exec` pipe. They are good for ratios, not for absolute broker capacity.
* **Validity checks for every `sdm load http` run:** `dropped_client` is 0, `achieved_rps` is within 2% of the target, the generator uses well under one core. If a check fails the run says nothing about the server.
* `sdm load` and `sdm backend` are not bit-reproducible (real clocks). Repeat runs and report spread. `sdm sim` and `sdm gen` are deterministic for a given `--seed`; every lab passes an explicit seed.
* **Data volume guidance.** Each lab gives a *quick path* (about 1M messages or rows, minutes) and a *full path* (20M-100M, tens of minutes to hours). Do the quick path first. Estimate disk before the full path: `sdm gen events --count 100000 --seed 1 | wc -c` gives bytes per 100k rows; multiply. 20M events is a few GB; 100M is tens of GB and only sensible with a size-capped topic (`retention.bytes`) or by streaming without keeping the data.
* Ports used: ingest API 9400, worker admin 9410-9419, stand-in downstreams 9301-9303, proxies 19301-19303 with admin 19391-19393, Postgres 5432, Redpanda 9092.

### 0.1 Reusable lab components (you write these once, in any language)

Several labs reuse these small programs. Build them to the spec; the acceptance checks tell you when they are right.

**Component W: worker (consumer).** A long-running process with these settings (flags or env vars, your choice).

| Setting | Meaning |
|---|---|
| `topic`, `group` | what to consume |
| `service_ms` | per-message processing delay (sleep) before the effect; default 5 |
| `effect` | `none`, or `pg` (apply the effect in Postgres, see each lab) |
| `commit` | `after` (commit offsets only after the effect is durable, in batches of `commit_every` messages, default 500) or `before` (commit when the batch is fetched) |
| `dedup` | `off` or `on` (inbox table in the same transaction as the effect) |
| `crash_after_effect_prob` | probability, per message, of calling an immediate kill of the process (no cleanup) after the effect commits and before the offset commit; 0 default |
| `session_timeout_ms`, `heartbeat_ms` | group membership timers; defaults here 6000 and 2000 |

Admin HTTP on its own port (9410 + instance number): `GET /stats` returns JSON `{"processed": n, "effects_applied": n, "duplicates_skipped": n, "committed_offsets": {"<partition>": n}}`; `POST /config` accepts `{"service_ms": n}` and takes effect immediately. Acceptance check: with `service_ms=10`, a single worker on a pre-filled 10,000-message topic finishes in 100-130 s and `GET /stats` agrees with `RPK group describe <group>`.

**Component P: ingest API.** `POST /events` with a JSON body produces the body to topic `$TOPIC` (key taken from the JSON field `key` if present) and returns `202` after the broker acknowledged it (`acks=all`), `503` with `Retry-After: 1` if the producer buffer is full or the broker is unreachable for more than 2 s. `GET /stats` returns `{"accepted": n, "rejected": n}`. Port 9400. Acceptance check: after `sdm load http --url http://localhost:9400/events --method POST --body-file body.json --rps 200 --duration 20s`, the P `accepted` counter equals the report's `ok_2xx` and the sum of `RPK topic describe -p` high watermarks equals `accepted`.

Everything else (stand-in downstream services) uses `sdm backend` and `sdm proxy`.

---

## Lab 1: Queue math with the simulator (no containers)

**Goal.** Verify the stability condition, the hockey stick, Little's law and the effect of a bounded queue, so that every later live number has a prediction to be compared with.

**Prerequisites.** `sdm` built. Seeds below are fixed.

**Tasks.**

1. *Hockey stick.* Single server, mu = 1,000/s, exponential service. Run five arrival rates; simulated time is cheap, so use a long window.
   ```sh
   for L in 500 800 900 950 990; do
     echo "lambda=$L"; sdm sim queue --arrival-rate $L --service-rate 1000 --servers 1 --duration 20000s --seed 81
   done
   ```
2. Fill a table: rho, L (theory rho/(1-rho)), mean sojourn (theory 1/(mu - lambda)), measured mean and p99 sojourn. For an M/M/1 queue the p99 sojourn is ln(100) = 4.6 times the mean (the sojourn time is exponential with rate mu - lambda).
3. *Little's law.* From the output of each run check `lambda_eff * W` against `little_L`.
4. *Pooling.* Same total capacity, split differently, at lambda = 900/s: one server at mu = 1,000 versus four servers at mu = 250 each.
   ```sh
   sdm sim queue --arrival-rate 900 --service-rate 1000 --servers 1 --duration 5000s --seed 82
   sdm sim queue --arrival-rate 900 --service-rate 250  --servers 4 --duration 5000s --seed 82
   ```
5. *Bounded queue.* Overload (lambda = 1,500, mu = 1,000) with a queue limit of 100, then 10,000:
   ```sh
   sdm sim queue --arrival-rate 1500 --service-rate 1000 --servers 1 --queue-limit 100   --duration 2000s --seed 83
   sdm sim queue --arrival-rate 1500 --service-rate 1000 --servers 1 --queue-limit 10000 --duration 2000s --seed 83
   ```

**What to measure.** `utilization`, `drop_rate`, `wait_ms` and `sojourn_ms` percentiles, `little_L`.

**Expected observations.** Theory for task 2 (mu = 1,000): rho 0.5, 0.8, 0.9, 0.95, 0.99 give L = 1, 4, 9, 19, 99 and mean sojourn 2, 5, 10, 20, 100 ms (p99 about 9, 23, 46, 92, 460 ms). Measured values agree within a few percent except at 0.99, where convergence is slow and run-to-run noise is larger (this is the point: at high rho even the *measurement* is unstable). The four-server pool has a larger mean service time (4 ms against 1 ms) and a visibly worse mean sojourn at the same total capacity; the queueing wait is smaller but service time dominates. Task 5: drop rate about 33% (1 - mu/lambda, since throughput is capped at mu) for both limits; with limit 100 the p99 wait is about 100 ms (100 items at 1 ms), with limit 10,000 it is about 10 s. The big queue did not reduce loss; it converted loss into latency.

**Break it.** Set lambda = mu = 1,000 with no queue limit and rerun with `--duration 1000s`, then `--duration 4000s`. The mean wait does not converge: it grows with the window. Explain why "average utilization is 100%" is not a stable operating point.

**Reflection.**
1. At what utilization would you alert if the p99 sojourn SLO is 50 ms and mu = 1,000/s?
2. Why is a queue limit a latency decision as much as a memory decision?
3. A consumer fleet runs at rho = 0.95. After a 5-minute outage how long to drain (use the lesson's formula), and what does that imply for provisioning?

**Cleanup.** None.

---

## Lab 2: Producing a million events: batching, acks and partitions

**Goal.** Measure how produce throughput depends on batch size, `acks`, and partition count, and see why sequential batched IO makes a log fast.

**Prerequisites.** Kafka stack up. Generate data once:
```sh
mkdir -p /tmp/m08 && cd /tmp/m08
sdm gen events --count 1m --seed 801 --format ndjson --out events-1m.ndjson
wc -lc events-1m.ndjson                    # rows and bytes: record the average message size
```
Full path: `--count 20m --seed 801` (a few GB). 100M only with a size-capped topic and a streamed pipe (no file).

**Tasks.**

1. Create topics with 1, 3 and 12 partitions (replication factor 1; there is one broker):
   ```sh
   for p in 1 3 12; do RPK topic create ev-p$p -p $p -r 1; done
   ```
2. Produce the file to each topic with `rpk` and time it (value only, no key, so partitioning is sticky/round-robin):
   ```sh
   time (cat events-1m.ndjson | RPK topic produce ev-p1 -f '%v\n' > /dev/null)
   ```
   Repeat for `ev-p3` and `ev-p12`. Run `RPK topic produce --help` and, if your version offers flags for `acks`, compression and batch size, repeat the 3-partition run with `acks=0` (or 1) versus `-1`, and with a larger batch size. Record every flag you used.
3. *Client-side check.* Write (or reuse) a tiny producer program with settings `partitions`, `acks`, `linger_ms`, `batch_bytes`, `record_count` that prints messages/s and MB/s at the end. Run the matrix `linger_ms in {0, 5, 50}` x `acks in {1, all}` against `ev-p3`, 1M records each.
4. Verify counts: `RPK topic describe ev-p3 -p` shows high watermarks; their sum must be exactly 1,000,000 per full run. Delete and recreate the topic between repeated runs so counts stay interpretable.

**What to measure.** Messages/s and MB/s per configuration; end-to-end time for 1M; sum of high watermarks; broker CPU (`docker stats sdm-redpanda`).

**Expected observations (hardware-dependent).** Single-process `rpk` piping 1M lines: tens of seconds to a couple of minutes (roughly 10k-100k msg/s; the pipe and the `docker exec` hop, not the broker, are often the limit). A tuned client with batching: several hundred thousand msg/s is plausible on a laptop for 200-byte messages, while `linger_ms=0` with `acks=all` is several times slower because every request carries few records. Partition count matters little for a single producer on one broker with one core (`--smp=1` in the compose file) and can even hurt slightly (more, smaller batches). The ratio between `linger_ms=0` and `linger_ms=50` is the lesson; expect 2x-10x.

**Break it.** (a) Stop the broker mid-run: `docker compose -f infra/compose/kafka.yml stop redpanda`, wait 10 s, start it again. Compare the number your producer thinks it sent with the high-watermark sum. With `acks=0` they differ; with `acks=all` and a retrying client, the sum is at least the number acknowledged, and may exceed the number of distinct records if retries duplicated (idempotence off). Repeat with the idempotent producer enabled and say what changed. (b) Re-run with 100-byte versus 5,000-byte messages for 200k records and note the MB/s versus msg/s difference.

**Reflection.**
1. Why does the same broker sustain more MB/s with bigger batches?
2. What does `acks=all` mean when the replication factor is 1? What would change with 3 replicas?
3. Which of your measurements would you NOT trust as the broker's capacity, and why?

**Cleanup.** `for p in 1 3 12; do RPK topic delete ev-p$p; done`

---

## Lab 3: Keys, ordering, hot partitions and re-partitioning

**Goal.** Measure partition skew from a Zipf-distributed key, verify per-key order, and see that increasing the partition count remaps keys.

**Prerequisites.** Kafka stack up.
```sh
cd /tmp/m08
sdm gen orders --count 1m --seed 802 --users 1000 --user-skew zipf:1.1 --no-header --out orders-1m.csv
# key = user_id (column 2), value = whole row
awk -F, '{print $2" "$0}' orders-1m.csv > keyed.txt
RPK topic create ord-keyed -p 6 -r 1
```
Full path: `--count 20m`.

**Tasks.**

1. *Predict.* From the CSV, compute the share of the hottest user and of the hottest partition under `hash(key) mod 6` (you cannot know the hash, so predict a range): hottest-user share is `sort/uniq -c` on column 2. For a Zipf(1.1) over 1,000 users it is about 18%; the hottest partition then carries about 0.18 + 0.82/6 = 0.31 of the traffic against a mean of 0.167 (1.9x).
   ```sh
   cut -d, -f2 orders-1m.csv | sort | uniq -c | sort -rn | head -5
   ```
2. *Measure.* Produce with keys (`%k` and `%v` splits the line on the first space):
   ```sh
   RPK topic produce ord-keyed -f '%k %v\n' < keyed.txt
   RPK topic describe ord-keyed -p        # high watermark per partition
   ```
3. *Order check.* For the hottest user consume the topic with a format that prints partition, offset and key, and assert that all records of one key are in one partition and that their `id` column is increasing in offset order (the generator emits ids ascending):
   ```sh
   RPK topic consume ord-keyed -o start -f '%p %o %k %v\n' -n 1000000 > consumed.txt
   awk '{print $3, $1}' consumed.txt | sort -u | awk '{c[$1]++} END{for(k in c) if(c[k]>1) bad++; print "keys in >1 partition:", bad+0}'
   ```
4. *Re-partition.* Add partitions and measure how many keys land elsewhere:
   ```sh
   RPK topic add-partitions ord-keyed --num 6          # 6 -> 12
   RPK topic produce ord-keyed -f '%k %v\n' < keyed.txt
   ```
   Then for each user compute the set of partitions that its records occupy across both batches; count users that now occupy two partitions.

**What to measure.** Per-partition message share; max/mean ratio; the number of users in more than one partition after step 4; whether per-key id order holds within each partition.

**Expected observations.** Step 2: the hottest partition holds 25%-35% (between 1.5x and 2.1x the mean) depending on which partition the hottest keys hash to, and the remaining partitions vary because the next few users are also heavy; it will not look uniform. Step 3: zero keys span more than one partition; per-key id order holds. Step 4: with `hash mod P` and a doubling from 6 to 12, a key keeps its partition with probability 1/2 (h mod 12 equals h mod 6 for half of the residues), so about half of the 1,000 users (400-600) end up in two partitions. That count is the ordering damage.

**Break it.** Salt the hot key: produce again into a new 12-partition topic with key `user_id:(id mod 8)`. Recompute max/mean (it drops toward 1.1-1.3) and re-run the order check per original user: ordering across salts is now gone for that user. State which business invariants survive.

**Reflection.**
1. When is per-user order required, and when is per-order order enough? How does that change your key?
2. Why does a consumer fleet larger than the partition count not help?
3. A 6-partition topic must grow to 12 in production without losing per-key order. List two migration plans.

**Cleanup.** `RPK topic delete ord-keyed`

---

## Lab 4: Consumer groups, rebalances and zombies

**Goal.** Measure the processing pause when a group member dies or leaves, compare graceful and abrupt exits, and observe a zombie consumer that keeps working after being evicted.

**Prerequisites.** Kafka stack up; Component W built. Fill a topic:
```sh
cd /tmp/m08
RPK topic create work-6 -p 6 -r 1
sdm gen events --count 1m --seed 803 --format ndjson | RPK topic produce work-6 -f '%v\n' > /dev/null
```
Full path: 20M events (reuse `events-1m.ndjson` several times).

**Tasks.**

1. Start 3 instances of W (group `g1`, topic `work-6`, `service_ms=2`, admin ports 9411-9413, `effect=none`, `commit=after`, `session_timeout_ms=6000`, `heartbeat_ms=2000`). Confirm assignment: `RPK group describe g1` shows 2 partitions per member.
2. Run a sampler that polls the three `/stats` endpoints once a second and writes `t,processed_total` to a file. (Any language or a shell loop with `curl` and `jq`.)
3. At t = 60 s send **SIGTERM** (graceful: the worker closes the consumer, leaving the group) to member 3. Find the gap: the longest run of seconds in which the group's total progress was below 20% of its steady rate.
4. Restart member 3 (a join) and measure the gap again.
5. At t = 180 s send **SIGKILL** to member 2. Measure the gap.
6. Repeat tasks 3 and 5 with the cooperative-sticky assignor (or your client's equivalent) if the client library supports it, and with static group membership (a fixed instance id) for the restart in task 4.

**What to measure.** Steady total rate (msg/s); pause duration for each event; `RPK group describe g1` state transitions (`Stable`, `PreparingRebalance`, `CompletingRebalance`); duplicate count if you also record `(partition, offset)` pairs and count repeats.

**Expected observations.** Steady rate about 3 x 500 = 1,500 msg/s minus overhead (service 2 ms per message; hardware dependent). Graceful leave: pause of about 0 to 3 s. Join: similar. SIGKILL: pause about `session_timeout_ms` (6 s) plus 1-3 s of rebalance, so 7-10 s. With the cooperative protocol the surviving members keep consuming their retained partitions and the pause affects only the moved partitions; with the eager protocol everything stops. Duplicates after SIGKILL: up to `commit_every` messages per partition (the uncommitted tail) are redelivered: expect hundreds, bounded by 500 x partitions-owned-by-the-dead-member.

**Break it.** *Zombie.* Send SIGSTOP to member 1 for 20 s (longer than the session timeout; the process is frozen, not dead), then SIGCONT. During the freeze the group rebalances and another member takes its partitions. After SIGCONT, member 1 may process buffered messages and attempt a commit before it notices it was evicted. Record `(partition, offset)` pairs from both members: the overlap is work done twice by two live consumers. Then add a fence: the worker writes `generation_id` (or a member epoch) with each effect in Postgres and the sink rejects writes with an older epoch (`UPDATE ... WHERE epoch <= $mine`); re-run and show the overlap no longer changes the effect table.

**Reflection.**
1. Why is "kill -9" slower to recover from than SIGTERM, and what parameter bounds it?
2. A consumer's processing sometimes takes 4 minutes for one message. Which timer evicts it, and what are your options?
3. Why did committing after processing not protect against the zombie?

**Cleanup.** Stop workers; `RPK group delete g1`; `RPK topic delete work-6`.

---

## Lab 5: Lag, burst absorption and backpressure

**Goal.** Predict backlog and drain time from mu, lambda and a burst; watch the lag metric; then add backpressure and watch the pressure move to the edge.

**Prerequisites.** Kafka stack up; Components P and W built. Use one partition and one worker so that mu is easy to reason about.
```sh
RPK topic create burst -p 1 -r 1
export TOPIC=burst      # start P with this topic
# start W: group gb, topic burst, service_ms=5, effect=none, commit=after, commit_every=100
```
Measure mu first: pre-fill 20,000 messages (`sdm gen events --count 20k --seed 804 --format ndjson | RPK topic produce burst -f '%v\n'`) and time the worker draining it with no input. Expect mu near 1000/5 = 200/s minus overhead (hardware-dependent; use your measured value below).

**Tasks.**

1. Predict (use mu = 200 and lambda = 120 if your measured mu is near 200; otherwise recompute): burst to 1,000 req/s for 20 s on top of the 120/s base. Peak backlog = (1000 - 200) x 20 = 16,000, plus a few hundred from the ramps; drain time after the burst = backlog / (mu - lambda) = 16,000 / 80 = 200 s.
2. Drive the ingest API open-loop with a profile that has a 20-second plateau at 1,000/s (the ramps are 1 s each):
   ```sh
   echo '{"key":"k","type":"OrderPlaced"}' > body.json
   sdm load http --url http://localhost:9400/events --method POST --body-file body.json \
     --header 'Content-Type: application/json' \
     --rps-profile "0s:120,30s:120,31s:1000,51s:1000,52s:120,340s:120" \
     --duration 340s --concurrency 512 --report json --out /tmp/m08/lab5.jsonl > /tmp/m08/lab5.json
   ```
3. While it runs, sample `RPK group describe gb` every second (the lag column) into a file with timestamps. Also compute time lag by consuming the committed offset's record timestamp (or have W export `now - record.timestamp` for the record it just processed).
4. Compare measured peak backlog and time-to-zero with the prediction.
5. *Little's law check.* During the plateau, mean time in queue for new messages is about backlog / mu; compare with the time lag at the end of the burst (about 16,000 / 200 = 80 s).
6. *Backpressure.* Change P so that it returns `429` (with `Retry-After: 2`) while the lag of group `gb` exceeds 2,000 messages (it may read lag from the broker or from W's `/stats`). Repeat the run and compare `status_counts`, peak lag and time-to-zero.

**What to measure.** Peak lag (messages and seconds), time to return to under 100 messages, `ok_2xx` versus `status_counts["429"]`, p99 ingest latency from the load report.

**Expected observations.** Without backpressure: peak lag 15,000-17,500, time-to-zero 190-230 s after the burst ends (+/-10% for the mu estimate), zero client errors, ingest p99 stays small (the broker absorbs it); users' items wait up to about 80 s (time lag). With the 2,000-message gate: peak lag about 2,000-2,500, up to 13,000-14,000 requests answered `429` during the burst (the clients, not the queue, hold the excess), time lag capped near 2,000/200 = 10 s, and the system drains in about 25 s. The same total work is done or rejected; the pressure changed place.

**Break it.** Make the consumer slower than the base load: `POST /config {"service_ms": 10}` (mu about 100 < lambda 120) at t = 0 of a steady 120/s run for 120 s. Lag grows linearly at lambda - mu = 20/s; confirm the slope against `RPK group describe`. Compute the time until lag exceeds a 10-minute retention if retention were that short, and set `retention.ms` on the topic to demonstrate what happens to the oldest unprocessed offsets when they expire (consumer receives an out-of-range offset; observe what your client's reset policy did and say whether it was loss or reprocessing).

**Reflection.**
1. Which of offset lag, time lag and lag trend would you page on, and what thresholds for an SLO of "95% of notifications within 30 s"?
2. Backpressure rejected 13k requests. Whose problem is that, and how should the client behave?
3. What is the right response when mu < lambda permanently?

**Cleanup.** Stop P and W; `RPK topic delete burst`; `RPK group delete gb`.

---

## Lab 6: At-least-once, duplicates and the idempotent consumer

**Goal.** Count duplicated and lost effects under crashes with each commit policy, then eliminate duplicates with an inbox table and prove the result with a checksum.

**Prerequisites.** Kafka and Postgres stacks up; Component W with `effect=pg`.
```sh
cd /tmp/m08
sdm gen orders --count 1m --seed 806 --no-header --out o1m.csv       # id,user_id,status,total_cents,currency,created_at
cut -d, -f1,4 o1m.csv > expected.csv                                  # order id, total_cents
sdm util checksum expected.csv                                         # record this value
awk -F, '{s+=$4} END{print s}' o1m.csv                                 # expected sum of totals
```
Produce messages whose value is the CSV line and whose key is the order id (`awk -F, '{print $1" "$0}' o1m.csv | RPK topic produce pay -f '%k %v\n'` on a topic `pay` with 3 partitions).

Schema for the sink:
```sql
CREATE TABLE ledger (
  seq        bigserial PRIMARY KEY,
  order_id   bigint  NOT NULL,
  amount     bigint  NOT NULL
);
CREATE TABLE inbox (
  consumer   text   NOT NULL,
  message_id text   NOT NULL,   -- use the order id: stable across redelivery
  PRIMARY KEY (consumer, message_id)
);
```
Worker behaviour for `effect=pg`: per message `INSERT INTO ledger(order_id, amount)`; with `dedup=on` the insert into `inbox ... ON CONFLICT DO NOTHING` and the ledger insert are in one transaction, and the ledger insert happens only if the inbox insert affected one row. Full path: 20M orders (Postgres will need a few GB; use `UNLOGGED` tables if you only care about counts, and say so).

**Tasks.**

1. Baseline, no crashes, `dedup=off`, `commit=after`: run to completion. Check: `SELECT count(*), count(DISTINCT order_id), sum(amount) FROM ledger;` equals (1,000,000; 1,000,000; the awk sum).
2. Crash run A: `dedup=off`, `commit=after`, `crash_after_effect_prob=0.0002` (one crash per 5,000 messages on average, restarted by a loop). Count `count(*) - count(DISTINCT order_id)` (duplicates) and `1,000,000 - count(DISTINCT order_id)` (losses).
3. Crash run B: `commit=before`, otherwise identical (truncate `ledger` first; reset the group with `RPK group delete`). Count duplicates and losses.
4. Crash run C: `commit=after`, `dedup=on`, same crash probability. Count again, and verify with the checksum:
   ```sh
   PSQL -At -c "COPY (SELECT order_id, amount FROM ledger ORDER BY order_id) TO STDOUT WITH CSV" > /tmp/m08/actual.csv
   sdm util checksum /tmp/m08/actual.csv      # must equal the checksum of expected.csv
   ```
5. Write the SQL auditor for the ledger as a single query returning one row of `(rows, distinct_orders, duplicates, missing)` where `missing` is computed against a loaded copy of the expected ids (`\copy` into table `expected`).

**What to measure.** Crashes (count of restarts), duplicates, losses, wall time (the inbox costs one extra index insert per message: measure the slowdown), checksum equality.

**Expected observations.** Run A: duplicates in the hundreds to low thousands (each crash re-delivers the uncommitted tail, up to `commit_every` = 500 messages per partition, on average about half of that), zero losses. Run B: zero duplicates, losses in the same order of magnitude as A's duplicates (each crash drops the fetched-but-unprocessed batch). Run C: zero duplicates, zero losses, checksum equal; throughput 10%-40% lower than A (hardware-dependent; the extra insert plus index). With 1M messages and one crash per 5,000, expect about 200 crashes; so duplicates are about 200 x 250 = 50,000 for A. Take your measured crash count and compare against `crashes x commit_every / 2` rather than trusting this round number.

**Break it.** Move the inbox insert into a *separate* transaction committed before the ledger insert, and crash between them (`crash_after_effect_prob` placed between the two). Show a lost effect: inbox says processed, ledger has no row. Then reverse the order (ledger first, inbox second) and show the duplicate. Finally, stop the broker (`docker compose -f infra/compose/kafka.yml restart redpanda`) mid-run with `dedup=on` and confirm the invariant still holds.

**Reflection.**
1. Why must the inbox row and the effect be in one transaction? Is a unique constraint on `ledger(order_id)` an alternative? What does it not cover (hint: effects that are not inserts)?
2. How long must inbox rows be retained, given a 7-day topic retention and a replay tool?
3. If the effect were an HTTP call to a payment provider, what would play the role of the inbox?

**Cleanup.** `PSQL -c "DROP TABLE IF EXISTS ledger, inbox, expected"`; delete the topic and group.

---

## Lab 7: Retry storms, backoff and jitter

**Goal.** Measure how retry policy shapes the load a recovering dependency receives.

**Prerequisites.** `sdm backend` as the dependency; a retrying client program (any language):

**Component R: retrying client.** Flags: `--url`, `--clients N` (concurrent logical callers, each making exactly one logical request), `--policy fixed|exp|full|decorrelated`, `--base-ms 100`, `--cap-ms 30000`, `--max-elapsed-ms 20000`. Each client retries on non-2xx or timeout (`--timeout 500ms` equivalent) until success or the elapsed budget. Writes one line per attempt to `--log FILE`: `epoch_ms,client_id,attempt,status`. Acceptance check: with the backend healthy, N attempts are logged and N succeed.

```sh
sdm backend --port 9301 --name dep
cfg 9301 '{"error_rate": 1.0}'          # dependency is down: every request returns 500
```

**Tasks.**

1. Start R with `--clients 2000 --policy fixed --base-ms 100`. After 2 s, heal the dependency: `cfg 9301 '{"error_rate": 0}'`. Repeat for `exp`, `full` and `decorrelated`, each from a fresh backend state.
2. Bucket attempts into 50 ms buckets (`awk '{b=int(($1-t0)/50); c[b]++} END{for (k in c) print k, c[k]}'`), and compute for each policy: total attempts, peak attempts in any 50 ms bucket **after the heal time** (excluding the initial burst), and the time at which the last client succeeded.
3. Use `sdm util histogram` on the per-client number of attempts to get percentiles.
4. *Retry budget.* Add a client-side budget: retries may not exceed 10% of first attempts within any 10 s window (excess retries are dropped and the logical request fails). Rerun `full` with the dependency down for 10 s and compare total attempts.

**What to measure.** Total attempts; peak 50 ms bucket after recovery; last-success time; failed logical requests under the budget.

**Expected observations (simulated expectation for N = 2,000, healing at 2 s, base 100 ms, cap 30 s; live numbers vary with timer jitter).** `fixed`: about 40,000 attempts in total (20 per client) and every 100 ms wave carries all 2,000 clients. `exp` (no jitter): about 12,000 attempts, waves at about 0.1, 0.3, 0.7, 1.5 and 3.1 s with 2,000 requests in a single 50 ms bucket each; the post-heal wave at 3.1 s hits the recovering dependency with all 2,000 at once. `full` jitter: about 13,500-14,500 attempts, no bucket after the heal above about 100-150 (a 15x-20x lower peak than the unjittered variants), but the last client may succeed 10+ seconds after the heal because some draw long sleeps. Jitter trades tail completion time for a gentle load on the dependency.

**Break it.** Give the backend a small capacity (`cfg 9301 '{"max_concurrent": 20, "queue_len": 20, "latency_ms": {"dist":"const","mean":20}}'`) and rerun `exp` after healing: the post-heal wave of 2,000 overloads it (503s), so the dependency is kept down by its own clients. Show that `full` jitter lets it recover. Note `stats 9301` rejected counts.

**Reflection.**
1. Three layers each retry 3 times. How many requests reach the bottom for one user request in the worst case? Which layer should retry?
2. Why does a retry need an idempotency key, and who generates it?
3. Why is a retry budget a better knob than a maximum attempt count?

**Cleanup.** Stop the backend and client.

---

## Lab 8: Poison messages, the DLQ and the failure-rate breaker

**Goal.** Reproduce a stuck partition, fix it with bounded retries and a dead-letter topic, redrive after a fix, and stop a systemic failure from filling the DLQ.

**Prerequisites.** Kafka stack up; Component W extended with: `max_attempts` (default 1, here 3), `dlq_topic` (empty = none), `breaker` (`off` or `on`: if more than 5% of the last 200 results failed, pause consumption for 10 s instead of dead-lettering), and a downstream call: for each message, `GET http://localhost:9302/work?ms=2`, whose failure (non-2xx) counts as a transient failure; an undecodable message is a permanent failure.

```sh
cd /tmp/m08
sdm gen orders --count 1m --seed 808 --no-header --format ndjson --out o1m.ndjson
# Poison: replace every 100,000th line by a malformed record (10 poison messages in 1M)
awk 'NR%100000==0{print "{not json"; next} {print}' o1m.ndjson > poisoned.ndjson
RPK topic create orders-in -p 3 -r 1; RPK topic create orders-dlq -p 1 -r 1
RPK topic produce orders-in -f '%v\n' < poisoned.ndjson > /dev/null
sdm backend --port 9302 --name downstream
```

**Tasks.**

1. *Stuck partition.* Run W with `max_attempts=infinite` (retry the same record forever with 100 ms sleeps) and no DLQ. Observe `RPK group describe`: the current offset of the partition holding the first poison record freezes at that offset, while the other partitions keep advancing until they reach their own poison records. Production has finished, so a stuck partition shows constant non-zero lag. Record how many records sit behind the poison offset on each partition.
2. *DLQ.* Run W with `max_attempts=3`, `dlq_topic=orders-dlq`, which on exhaustion publishes the raw bytes plus headers (`orig-topic`, `orig-partition`, `orig-offset`, `error`, `attempts`) and then commits past it. Check: `RPK topic describe orders-dlq -p` shows exactly 10 records; consumers processed 999,990.
3. *Inspect and redrive.* Fix the data (replace the malformed payloads with valid ones, or fix the parser): write a redrive tool that reads `orders-dlq`, repairs each record and republishes it to `orders-in` with the same key. Verify that the final count of processed distinct orders is 1,000,000 (use an inbox table as in lab 6, or count distinct ids).
4. *Systemic failure.* Run W with `breaker=off`, `max_attempts=3`, and make the downstream fail for 60 s: `cfg 9302 '{"error_rate": 1.0}'` then `cfg 9302 '{"error_rate": 0}'`. Count DLQ depth afterwards. Repeat with `breaker=on`.

**What to measure.** Stuck-partition offset and lag; DLQ depth; number of valid messages in the DLQ after a systemic failure; consumption pause durations with the breaker; final processed count.

**Expected observations.** Task 1: the partition holding the poison message stops at that offset forever; every record behind it on that partition is delayed indefinitely (about 333k records per partition in total, so tens to hundreds of thousands are stuck depending on where the first poison record landed) while the other partitions run on until their own first poison record: a pure head-of-line blocking symptom. Task 2: 10 DLQ records, all with full provenance. Task 3: redrive restores the 10 orders; end state 1,000,000 distinct. Task 4 without the breaker: tens of thousands of *valid* messages dead-lettered (rate x 60 s: at 1,000 msg/s about 60,000, hardware-dependent) and then all need redriving; with the breaker the DLQ stays near 0 and lag grows during the outage instead, draining after recovery.

**Break it.** Corrupt a message in the middle of the DLQ itself (flip one byte in the stored payload using a one-off tool, or add an unknown field with a different type) and show that your redrive tool must not itself get stuck: it needs its own bounded attempts and a "parked" outcome. Specify how a human is alerted (a metric `dlq_depth > 0 for 5m`).

**Reflection.**
1. What provenance would you wish you had stored when the first DLQ record arrives at 3 a.m.?
2. Why is dead-lettering a business rejection (insufficient funds) wrong?
3. If per-order ordering matters, what happens to order 42's later events while its first event sits in the DLQ?

**Cleanup.** Stop W and the backend; delete topics `orders-in`, `orders-dlq` and the group.

---

## Lab 9: The dual write, the outbox, and the sequence gap

**Goal.** Reproduce lost events with a naive write-then-publish service, fix it with a transactional outbox, measure the duplicates it introduces, and demonstrate why high-water-mark polling of a `bigserial` loses rows.

**Prerequisites.** Kafka and Postgres stacks up. Build **Service O** (any language):

* `POST /orders` with JSON `{"order_id": n, "amount_cents": n}` inserts into `orders(order_id, amount_cents, status)` with status `PLACED`, then emits event `OrderPlaced` (key `order_id`, value JSON with `event_id`, `order_id`, `amount_cents`) to topic `order-events`, and responds `201`.
* Env var `MODE=naive` does: commit the DB transaction, then publish. `MODE=outbox` does: insert into `outbox` in the same transaction as the order, respond `201`; a relay thread (poller) publishes unpublished outbox rows ordered by id and marks them published.
* Env var `CRASH_POINT=after_commit` makes the process exit immediately (no cleanup) after the DB commit, with probability `CRASH_PROB`; a supervisor loop restarts it.
* Schema:
  ```sql
  CREATE TABLE orders (
    order_id     bigint PRIMARY KEY,
    amount_cents bigint NOT NULL,
    status       text   NOT NULL DEFAULT 'PLACED'
  );
  CREATE TABLE outbox (
    id           bigserial PRIMARY KEY,
    event_id     uuid   NOT NULL DEFAULT gen_random_uuid(),
    order_id     bigint NOT NULL,
    event_type   text   NOT NULL,
    payload      jsonb  NOT NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    published_at timestamptz
  );
  CREATE INDEX outbox_unpublished ON outbox (id) WHERE published_at IS NULL;
  ```
  `gen_random_uuid()` is built into Postgres 13 and later.

Client load: `sdm load http` sends one fixed body, so it cannot create distinct orders. Write a small driver script (any language) that POSTs sequential order ids 1..100000 at about 200/s, retrying a failed connection with the **same** order id. Acceptance: 100,000 distinct ids submitted and each eventually answered `201`. You may run `sdm load http` against the service's `GET /health` alongside it purely as an independent latency probe.

**Tasks.**

1. `MODE=naive`, `CRASH_PROB=0.001`. Submit 100,000 orders. Count orders without events: consume `order-events` to a file of order ids and `comm` against `SELECT order_id FROM orders`. Expect about 100 crashes and about 100 lost events.
2. `MODE=outbox`, `CRASH_PROB=0.001` at the same crash point. Repeat. Count orders without events (should be 0) and events published more than once (`sort | uniq -d`).
3. Add a crash point in the relay between publish and mark-published (`CRASH_POINT=after_publish`, probability 0.001 per batch). Count duplicates and show that every duplicate carries the same `event_id`.
4. *Latency.* Measure order-to-event delay (outbox `created_at` to broker timestamp) for poll intervals 1 s and 50 ms; compute the DB query load of the relay (`SELECT calls FROM pg_stat_statements WHERE query ILIKE '%outbox%'`).
5. *The gap.* In two psql sessions (A and B):
   ```sql
   -- session A
   BEGIN;
   INSERT INTO outbox (order_id, event_type, payload) VALUES (1, 'OrderPlaced', '{}');   -- gets id N, uncommitted
   -- session B
   INSERT INTO outbox (order_id, event_type, payload) VALUES (2, 'OrderPlaced', '{}');   -- gets id N+1, autocommit
   SELECT max(id) FROM outbox;                                                         -- a high-water-mark poller reads N+1
   -- session A
   COMMIT;
   -- session B (the "poller" with last_seen = N+1)
   SELECT id, order_id FROM outbox WHERE id > (SELECT max(id) FROM outbox WHERE order_id = 2);  -- misses row N forever
   SELECT id, order_id FROM outbox WHERE published_at IS NULL ORDER BY id;                      -- the safe query sees both
   ```

**What to measure.** Orders, events, orders-without-events, distinct versus total events; outbox rows pending over time; relay query rate.

**Expected observations.** Naive: events missing for roughly (orders x crash_prob) = 100 (Poisson-ish; 70-130). Outbox: 0 missing. Duplicates appear only with the relay crash point: roughly 0.001 x number of batches x batch size; all duplicates share an `event_id`, so a consumer that dedups on `event_id` sees each once. Latency: about half the poll interval on average (25 ms vs 500 ms) plus publish time; the 50 ms poller issues about 20 queries/s while idle (cheap with the partial index; note the number). The gap experiment: the first query misses the row; the `published_at IS NULL` query returns both.

**Break it.** (a) Pause the broker (`docker pause sdm-redpanda`) for 30 s during load in `MODE=outbox` and watch pending rows grow (`SELECT count(*) FROM outbox WHERE published_at IS NULL`) while `POST /orders` still returns 201: the outbox decouples availability. Unpause and measure the drain time against `backlog / (mu_relay - lambda)`. (b) Pause it again and make the relay's publish timeout shorter than the broker's recovery so that publishes land but acks time out; count duplicates.

**Reflection.**
1. What does the outbox convert "lost event" into, and where does the cost land?
2. Which change makes the poller safe against sequence gaps without CDC?
3. With multiple relay instances, how do you keep per-order event order?

**Cleanup.** `docker unpause sdm-redpanda`; `PSQL -c "DROP TABLE IF EXISTS orders, outbox"`; delete the topic.

---

## Lab 10: A Postgres-backed work queue: SKIP LOCKED, leases and throughput

**Goal.** Measure the claim throughput of a table queue with and without `SKIP LOCKED`, and show that a lease shorter than the job time duplicates work.

**Prerequisites.** Postgres stack up. `pgbench` runs inside the container.
```sql
-- run via PSQL
CREATE TABLE jobs (
  id          bigserial PRIMARY KEY,
  payload     text        NOT NULL DEFAULT '',
  state       text        NOT NULL DEFAULT 'ready',   -- ready | running | done | dead
  priority    int         NOT NULL DEFAULT 0,
  run_at      timestamptz NOT NULL DEFAULT now(),
  locked_until timestamptz,
  attempts    int         NOT NULL DEFAULT 0
);
CREATE INDEX jobs_claim ON jobs (priority DESC, run_at) WHERE state = 'ready';   -- claimed rows leave the index, so claim cost stays flat
INSERT INTO jobs (payload) SELECT 'job ' || g FROM generate_series(1, 1000000) AS g;   -- quick path: 1M
ANALYZE jobs;
```
Full path: 20M rows (about 3 GB with the index; `generate_series(1, 20000000)`, takes minutes).

Claim script (save inside the container as `/tmp/claim.sql`):
```sh
docker compose -f infra/compose/postgres.yml exec -T postgres sh -c 'cat > /tmp/claim.sql' <<'EOF'
UPDATE jobs SET state = 'running', locked_until = now() + interval '30 seconds', attempts = attempts + 1
WHERE id IN (
  SELECT id FROM jobs
  WHERE state = 'ready' AND run_at <= now()
  ORDER BY priority DESC, run_at
  FOR UPDATE SKIP LOCKED
  LIMIT 10)
RETURNING id;
EOF
```

**Tasks.**

1. Claim throughput with 1, 4, 16 concurrent clients:
   ```sh
   for c in 1 4 16; do
     docker compose -f infra/compose/postgres.yml exec -T postgres pgbench -n -f /tmp/claim.sql -c $c -j $c -T 20 -U app app
   done
   ```
   Record TPS (each transaction claims 10 jobs) and latency average. Reset between runs by recreating the rows (faster than updating them): `TRUNCATE jobs RESTART IDENTITY; INSERT INTO jobs (payload) SELECT 'job ' || g FROM generate_series(1, 1000000) g; ANALYZE jobs;`
2. Create `/tmp/claim_noskip.sql` identical but with `FOR UPDATE` only (no `SKIP LOCKED`). Repeat with 1, 4, 16 clients.
3. *Lease duplication.* Write a worker (any language) that claims one job with the 30 s lease replaced by a configurable lease, "works" for a time drawn from lognormal(median 1 s, p99 4 s), and marks `done`. Run 8 workers over 5,000 jobs with lease = 2 s, then 6 s, then 30 s. Count jobs with `attempts > 1`. A reclaim query is needed: ready jobs, or running jobs where `locked_until < now()`.
4. Add the heartbeat (extend `locked_until` every lease/3 while working) and repeat the 2 s lease.

**What to measure.** TPS and p50/p99 transaction latency per client count; number of jobs claimed twice; wait events in `pg_stat_activity` (`SELECT wait_event_type, wait_event, count(*) FROM pg_stat_activity GROUP BY 1,2`).

**Expected observations (hardware-dependent).** With `SKIP LOCKED`: TPS scales from 1 client to 4 clients (about 3x-4x) and flattens somewhere around 8-16 clients; total claims on the order of thousands to low tens of thousands of jobs/s. Without `SKIP LOCKED`: at 4 and 16 clients throughput is flat or lower than with one client because concurrent claimers block on the same top rows (row lock waits dominate; `wait_event_type = Lock`), and under `READ COMMITTED` blocked statements re-check their rows after the lock holder commits, so a transaction may claim fewer than 10 rows. Duplication: lease 2 s versus a job time distribution with median 1 s and p99 4 s gives about 12% of jobs processed twice (the fraction of jobs longer than the lease: for a lognormal with median 1 s and p99 4 s, sigma = ln 4 / 2.326 = 0.60, so P(T > 2 s) = P(Z > ln 2 / 0.60 = 1.16) = 12%; recompute for the distribution you chose); 6 s gives about 0.1%; 30 s about 0; the heartbeat removes duplicates except from true crashes.

**Break it.** Kill -9 a worker holding 10 claimed jobs (lease 30 s) and measure recovery latency: the jobs stay invisible for the whole lease. Then mark a job always failing (the worker throws) and show the retry loop without an attempts cap monopolizes a worker; add `attempts >= 5 => state='dead'` and a metric on dead jobs.

**Reflection.**
1. When does `SKIP LOCKED` give you a possibly different ordering than the `ORDER BY` suggests, and does it matter?
2. At what scale would you switch to a broker, and which signals tell you?
3. Why is a heartbeat from a wedged process dangerous, and what bounds it?

**Cleanup.** `PSQL -c "DROP TABLE jobs"`.

---

## Lab 11: A saga under injected faults (sdm proxy)

**Goal.** Run an order saga across three downstream calls with faults injected on the network, and verify that every order ends in exactly one terminal state with consistent side effects, and that compensation is retried until it succeeds.

**Prerequisites.** Postgres up. Three stand-in downstreams via `sdm backend` (they accept `GET /work?ms=N`; see Tool requests for why this is a GET stand-in), each behind a fault-injecting proxy:
```sh
: > /tmp/m08/pids
for i in 1 2 3; do
  sdm backend --port 930$i --name svc$i & echo $! >> /tmp/m08/pids   # 9301 payment, 9302 inventory, 9303 shipping
  sdm proxy --listen :1930$i --upstream localhost:930$i --admin :1939$i & echo $! >> /tmp/m08/pids
done
sdm util wait-http http://localhost:19301/health --timeout 30s
```
Build **Orchestrator S** (any language): `POST /orders {order_id, sku, amount_cents}` persists a saga row, then executes three steps in order: (1) reserve inventory (call port `19302`), (2) charge payment (port `19301`; this is the **pivot**: once it succeeds the order will ship), (3) create shipment (port `19303`). Every call is `GET /work?ms=5` with header `Idempotency-Key: <order_id>:<step>` and a 500 ms timeout. State is written to Postgres *before* each call (`saga(order_id, state, step_attempts, updated_at)`, `saga_log(order_id, step, outcome, at)`). A recovery loop resumes sagas stuck in a non-terminal state for more than 5 s. Failure policy: steps 1 and 2 are retried up to 3 times, then the saga compensates (release inventory; also send an idempotent `void` for the payment because a timed-out charge has an unknown outcome) and ends `CANCELLED`; step 3 is retried until success with full jitter. Terminal states: `COMPLETED`, `CANCELLED`. `GET /orders/{id}` returns the state. Because `sdm backend` keeps no per-key state, the audit is on the orchestrator side (`saga`, `saga_log`) plus the backends' `served` counters.

Driver: `sdm load http` sends one fixed body, so use a small script (any language) that posts distinct order ids at a set rate.

**Tasks.**

1. Happy path: 10,000 orders at 100/s. Auditor SQL (write it): `SELECT state, count(*) FROM saga GROUP BY 1;` shows only `COMPLETED`, and `saga_log` has exactly 3 successful steps per order.
2. Fault on the pivot: `curl -X POST localhost:19391/faults -d '{"drop_rate":0.2}'` (the payment proxy admin; `GET /faults` shows state and `DELETE /faults` clears it). Rerun 10,000 orders. Count retries per step from `saga_log` and confirm that after a 60 s settling period every order is terminal.
3. Post-pivot outage: `cfg 9303 '{"error_rate":1.0}'` for 30 s mid-run, then heal. Orders stall after the payment step with growing attempt counts and then complete; none may be cancelled (the payment was taken).
4. Pre-pivot outage: `cfg 9302 '{"error_rate":1.0}'` for 5 s mid-run. Orders arriving in the window must end `CANCELLED` and must never have a payment step recorded.
5. Write one SQL auditor over `saga` and `saga_log` (wrapped in a script that exits 1 on failure) that reports: any non-terminal order older than 60 s; any `COMPLETED` order without a successful payment; any `CANCELLED` order with a payment success and no void; any inventory reservation without a release for cancelled orders.

**What to measure.** Terminal-state counts; retries per step; time-to-terminal distribution (use `sdm util histogram` on per-order durations); backend `served` versus orders; orders stuck beyond the settling period (must be 0).

**Expected observations.** Task 2: an order is cancelled only if all 3 payment attempts fail; with a 20% per-call failure that is 0.2^3 = 0.8%, so about 80 of 10,000 (range 50-120) end `CANCELLED`, the rest `COMPLETED`. Each order makes 1.25 payment calls on average (1 + 0.2 + 0.04 + ...); calls whose connection was dropped before being forwarded are not counted by the backend, so expect payment `served` at 1.05x-1.25x orders. Time-to-terminal: p50 about 20-40 ms, p99 from several hundred ms to a few seconds under faults (hardware-dependent). Task 3: p99 time-to-terminal in the outage window is about the outage length plus jitter. Task 4: a 5 s window at 100/s cancels about 500 orders. Zero stuck orders after settling if the recovery loop works.

**Break it.** Kill -9 the orchestrator at random times (a loop that kills it every 5-15 s and restarts it). The auditor must still pass after settling; orders that were mid-call at a crash are resumed from the persisted state and calls repeat with the same idempotency key. Show the evidence in `saga_log` (repeated attempts, one success). Then deliberately remove the "write state before the call" rule and show an order with an unmatched reservation.

**Reflection.**
1. What is the pivot in your saga, and why must steps after it be retryable forever?
2. What anomaly can a user see during the saga (lack of isolation), and what semantic lock prevents harm?
3. With choreography instead of orchestration, where would the timeout for a lost reply live?

**Cleanup.** `xargs kill < /tmp/m08/pids` (stops the six background processes); `PSQL -c "DROP TABLE IF EXISTS saga, saga_log"`.

---

## Lab 12: Replay, rebuilding a projection, and schema evolution

**Goal.** Rebuild a read model by replaying a topic into a new consumer group, verify it equals the live one, ensure replays do not repeat side effects, and test compatibility rules with a tolerant reader.

**Prerequisites.** Kafka and Postgres up. Events topic with a defined envelope:
```json
{"event_id":"...","type":"OrderPlaced","version":1,"order_id":123,"user_id":45,"total_cents":2599,"occurred_at":"2024-05-01T12:00:00Z"}
```
```sh
cd /tmp/m08
sdm gen orders --count 1m --seed 812 --no-header --out o.csv
# build envelope events with awk (event_id = "o-"+id, deterministic), produce key=order_id
awk -F, '{printf "%s {\"event_id\":\"o-%s\",\"type\":\"OrderPlaced\",\"version\":1,\"order_id\":%s,\"user_id\":%s,\"total_cents\":%s,\"occurred_at\":\"%s\"}\n",$1,$1,$1,$2,$4,$6}' o.csv > env.txt
RPK topic create order-events-v -p 3 -r 1
RPK topic produce order-events-v -f '%k %v\n' < env.txt > /dev/null
```
Projection: table `user_spend(user_id bigint primary key, orders bigint, total_cents bigint)`, updated by a consumer with inbox dedup on `event_id` (as in lab 6), group `proj-v1`. Also a side-effect handler (group `mailer`) that "sends a mail" by inserting `(event_id)` into `mail_sent` with a unique constraint.

**Tasks.**

1. Run `proj-v1` and `mailer` to completion. Record `sdm util checksum` on `COPY (SELECT user_id, orders, total_cents FROM user_spend ORDER BY 1) TO STDOUT WITH CSV`.
2. *Replay.* Create a new table `user_spend_v2` and run group `proj-v2` from offset 0 with a modified handler (also tracks `max_total_cents`). Verify the shared columns equal `user_spend` through the checksum of the common columns. Time it and compute events/s.
3. Reset the *mailer* group to offset 0 (`RPK group seek mailer --to start` where your rpk version has it, otherwise delete the group and consume from the start). Run it again. `SELECT count(*) FROM mail_sent` must not change (the guard works). Remove the guard and show the repeat.
4. *Schema evolution.* Produce 1,000 `OrderPlaced` events with `version: 2` (new order ids 1,000,001 to 1,001,000) that add an optional `coupon` field, plus 500 events of a new `type` value `OrderPriced`. A tolerant reader ignores unknown fields and unknown types (counted, not failed). Check that `proj-v1` (unchanged) applies the 1,000 v2 events and skips the 500 `OrderPriced` events.
5. Produce 10 `OrderPlaced` events (order ids 1,001,001 to 1,001,010) with a *breaking* change (`total_cents` renamed to `total`). The v1 consumer must route these to a DLQ with the raw bytes, not crash. Fix the consumer to read both names (an upcaster), redrive from the DLQ, and verify the projection now includes them.

**What to measure.** Replay rate; checksum equality; `mail_sent` count before and after the replay; DLQ depth; unknown-type counter.

**Expected observations.** Replay finishes at roughly the same per-message cost as the live run (the inbox path is cheap): minutes for 1M. Checksums equal. `mail_sent` stays at 1,000,000 (guarded replay); without the guard it doubles. Tolerant reader: zero DLQ records for v2 events; the breaking change produces exactly 10 DLQ records which, after the upcaster and redrive, bring `SELECT sum(orders) FROM user_spend` from 1,001,000 to 1,001,010; the 500 `OrderPriced` events show up only in the unknown-type counter.

**Break it.** Replay into the *live* table (`user_spend`) with a handler that is not idempotent (`orders = orders + 1`) and show every count doubled. Then do it with an idempotent handler keyed by `event_id` and show no change.

**Reflection.**
1. Why should replay go to a new group and a new table, and then switch?
2. Which retention and dedup-window settings must hold for a replay six months from now?
3. How would you do this schema change if consumers are owned by other teams and deploy on their own schedule?

**Cleanup.** Drop the tables, delete the topics and groups, `docker compose -f infra/compose/kafka.yml down -v` and `docker compose -f infra/compose/postgres.yml down -v` when you are finished with the module.

---

## Tool requests

Capabilities that would have made these labs simpler. They are not in `tools/CONTRACT.md`, so the labs above use workarounds.

1. `sdm load kafka` (produce at a target rate with keys, batching and acks options, with a latency histogram): the labs use `rpk` and learner-written producers; absolute produce numbers are therefore client-bound.
2. A Kafka-aware fault proxy (rewriting advertised listener addresses) so `sdm proxy` can sit between a client and a Redpanda broker; the labs use `docker pause`/`stop` instead.
3. `sdm sim queue --burst "at=..,len=..,rate=.."` (burst arrivals) so lab 5's burst arithmetic can be checked in the simulator before the live run.
4. A stateful `sdm backend --mode ledger` that implements `POST /charge` with `Idempotency-Key` semantics, stores outcomes, and exposes `/__admin/ledger` for audit (the saga lab and the project need a downstream with real, auditable state; learners write their own for the project).
5. `sdm gen events --key-skew zipf:S --users N` (a keyed, skewed event stream), instead of deriving keys from `gen orders`.
6. IMPLEMENTED: `sdm util checksum --columns` to hash a subset of CSV columns without preprocessing with `cut`.
