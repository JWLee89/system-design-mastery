# Module 16: Capstones, Design Reviews and Interview Practice

> Prerequisites: modules 00-15. This module integrates them. You will use every `sdm` subcommand, the Docker Compose stacks in `infra/`, and the templates in `templates/` (`design-doc.md`, `adr.md`, `review-checklist.md`, `postmortem.md`, `runbook.md`). Companion files: `labs.md`, `project.md`, `drills.md`, `review.md`.

## 1. Why this matters

Knowing the parts is not designing the whole. The typical failure pattern of an engineer who has read everything and built nothing integrated looks like this:

* **Local optimization, global failure.** A cache that is correct in isolation turns a database failover into a 40-minute outage because the cold cache sends 100% of reads to a freshly promoted replica (module 06 meets module 05).
* **Unexamined composition of availability.** Five dependencies at 99.9% each, called serially, give about 99.5% (0.999^5 = 0.995), roughly 3.6 hours of downtime per month, against a 99.9% promise.
* **Design that cannot be operated.** No one can say how to detect, mitigate or roll back the failure that the design itself makes likely.
* **Design that cannot be communicated.** The decision is right and the review still fails because the trade-off was never stated, the numbers were never shown, or the alternative was never named.

Staff-level work differs from senior work less in technical depth than in four habits: (1) deriving requirements and numbers before choosing components, (2) naming what you give up, (3) finding the failure that matters before production does, and (4) making the reasoning legible to people who must approve, build and operate it. This module trains those habits on four large projects, a review discipline, timed practice, and a 12-week plan.

Outcomes. By the end you can:

* Take a vague product statement to a signed-off spec with SLOs and a load model in under a day.
* Build, load test and break a system that integrates search, transactions, caching, queues, streaming and OLAP, and defend it with measurements.
* Run and survive a design review using a fixed checklist, and give a review that finds the real problems.
* Deliver a 45-minute design interview that scores at least 3 of 4 on every dimension of the rubric in section 11.
* Write an ADR and an RFC that a skeptical reader can approve or reject on their merits.

## 2. Mental model: a capstone is a hypothesis you try to falsify

A tutorial confirms that a design works. A capstone tries to prove that it does not. Every project below has the same loop.

```mermaid
flowchart LR
  R[Requirements and SLOs] --> E[Estimate: rps, bytes, nodes]
  E --> D[Design and ADRs]
  D --> B[Build to the spec]
  B --> L[Load scenario: sdm gen + sdm load]
  L --> M{SLOs met at target scale?}
  M -- no --> A[Find the bottleneck: USE and RED, queueing]
  A --> D
  M -- yes --> F[Failure scenario: kill, partition, slow, flood]
  F --> G{Hypothesis held?}
  G -- no --> A
  G -- yes --> W[Write it up: design doc + postmortem-style findings]
```

Three rules keep this honest.

1. **Predict before you measure.** Write the expected p99, throughput, recovery time and data-loss window in the design doc before running the scenario. A prediction that is never wrong means it was too vague to test.
2. **The scenario script is part of the deliverable.** If the result cannot be reproduced with one command and a seed, it is an anecdote.
3. **Every claim is attached to a number from your own run.** "Scales horizontally" is not a claim; "doubling API nodes from 2 to 4 raised the saturation point from 2,100 to 3,900 rps (1.86x), limited by a single Postgres primary at 78% CPU" is.

## 3. Capstone infrastructure and protocol

### 3.1 Scale ladder

A laptop cannot hold 100 million orders and serve 5,000 rps with production redundancy while Docker Desktop is also running three databases. So each capstone defines **levels**, and you state in your design doc which you reached.

| Level | Meaning | Typical laptop feasibility |
|---|---|---|
| L0 | Functional: all APIs work, acceptance tests pass on a tiny dataset | Always |
| L1 | Scaled-down: about 1/10 data, 1/10 to 1/5 traffic, real components and real failure injection | 16 GB RAM, 8 cores: yes |
| L2 | Full data volume with real traffic at the largest rate your hardware sustains | 32 GB+ and an NVMe disk, or a cloud VM |
| L3 | Target rate on full data, or L2 plus a **validated extrapolation** to the target | Optional; extrapolation method required (section 3.3) |

Required for completion: L1 plus a written extrapolation for what L1 does not show. L2 is a stretch goal.

### 3.2 Repository layout (language-agnostic)

```
capstone-NAME/
  spec.md            requirements, API, SLOs, load model (signed off before building)
  design/            design-doc.md (templates/design-doc.md), adr/NNNN-*.md
  deploy/            docker compose files, config
  scenarios/         run-baseline.sh, run-flash.sh, run-gauntlet.sh: one command each
  results/           raw sdm --out JSON, summaries, dashboards exported as PNG
  tests/             acceptance tests (AT-*), runnable with one command, exit code 0/1
  RESULTS.md         predicted vs measured table, bottleneck analysis
```

Implementation language and frameworks are your choice. Acceptance is by observable behavior over HTTP, SQL, files and metrics only.

### 3.3 Extrapolation methodology (when you cannot run the target)

Linear extrapolation from a single point is the most common way to be confidently wrong. Use this method.

1. **Measure at least four scales** geometrically spaced (for example 1k, 2k, 5k, 10k connections or 100k, 1M, 10M, 100M rows).
2. **Plot the resource against scale** (RSS, CPU%, p99, disk, open files). Fit the simplest model that explains it: constant + linear (per-item cost), or n log n (sorting, tree depth), or superlinear (a sign of contention or a hidden quadratic).
3. **Separate resources that scale with different variables.** Memory scales with connections; CPU scales with message rate; fan-out cost scales with room size; disk scales with retained bytes.
4. **State the limit that will bind first** at target scale (file descriptors, ephemeral ports at 65,535 per source IP and destination address/port tuple, kernel socket buffers, RAM, a single primary's write throughput, a single partition leader).
5. **Attach an uncertainty factor** (1.5x to 3x is honest for cross-machine extrapolation) and say what experiment would shrink it.
6. **List what extrapolation cannot show**: cache hit ratios change with data size, B-tree depth and buffer cache residency change, GC pauses and lock contention are nonlinear, and a cluster adds coordination costs a single node never shows.

Datasets do not extrapolate linearly for working-set effects. A Postgres table that fits `shared_buffers` and one at 40x the RAM behave as different systems; always state "fits in memory: yes/no" next to each measurement.

### 3.4 A scenario runner

Scenario scripts are shell. If you want structure (timestamps you can later join with the metrics), a tiny timeline runner is enough. The Rust sketch below runs a schedule of labeled shell steps and emits one JSON line per step. You use these timestamps to compute time-to-detect (TTD), time-to-mitigate (TTM) and data-loss windows from your Prometheus data. It is std-only; in dry-run mode it only prints. The `echo` commands stand in for real `docker`, `curl` and `sdm` invocations.

```rust
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

struct Step {
    at_s: u64,
    scenario: &'static str,
    shell: &'static str,
}

fn schedule() -> Vec<Step> {
    vec![
        Step { at_s: 0, scenario: "baseline", shell: "echo start-load" },
        Step { at_s: 120, scenario: "S1 node-loss", shell: "echo docker kill backend2" },
        Step { at_s: 180, scenario: "S1 heal", shell: "echo docker start backend2" },
        Step { at_s: 300, scenario: "S2 partition", shell: "echo curl -X POST :8474/faults -d '{\"partition\":true}'" },
        Step { at_s: 360, scenario: "S2 heal", shell: "echo curl -X DELETE :8474/faults" },
    ]
}

fn main() {
    let run = std::env::args().any(|a| a == "--run");
    let t0 = Instant::now();
    for s in schedule() {
        if run {
            let target = Duration::from_secs(s.at_s);
            if let Some(wait) = target.checked_sub(t0.elapsed()) {
                sleep(wait);
            }
        }
        let t = if run { t0.elapsed().as_secs_f64() } else { s.at_s as f64 };
        println!("{{\"t\":{t:.1},\"scenario\":\"{}\",\"cmd\":\"{}\"}}", s.scenario, s.shell.replace('"', "\\\""));
        if run {
            let status = Command::new("sh").arg("-c").arg(s.shell).status();
            if !matches!(status, Ok(st) if st.success()) {
                eprintln!("step failed: {}", s.scenario);
            }
        }
    }
}
```

The runner drifts by the command execution time, which is fine at second granularity. The load generator itself (`sdm load http`) is open-loop, so a stalled step never hides queueing.

### 3.5 Shared deliverables and rubric

Every capstone is scored on the same 100 points; per-capstone acceptance tests (AT) feed the first row.

| Criterion | Points | Evidence |
|---|---|---|
| Acceptance tests and correctness invariants | 30 | `tests/` exit code, invariant checks (no oversell, no loss, no duplicate effect) |
| SLO evidence at stated level | 20 | `RESULTS.md`: predicted vs measured, histograms from `--out`, bottleneck named |
| Design document | 20 | `templates/design-doc.md` fully filled; at least 5 ADRs with a rejected alternative each |
| Failure analysis | 20 | at least 6 failure injections with hypothesis, observation, mitigation, residual risk |
| Operability and cost | 10 | dashboards, alerts tied to SLOs, runbook for the top 3 failures, monthly cost estimate |

Scoring bands: below 60 redo the weakest criterion; 60-79 competent; 80-89 strong; 90+ would survive a staff-level review. Score yourself, then re-score after the section 7 review of your own design (or a peer's).

Hold-out rule: write the failure hypotheses and the numeric predictions into `design/` and commit them **before** the first failure run. Edit afterwards only by adding an "observed" column.

## 4. Capstone 1: Marketplace at scale

### 4.1 Product statement

An online marketplace: sellers list products, buyers browse a catalog, search, fill carts, place orders, pay through an external provider, and receive an order status. Periodically a **flash sale** exposes a small stock of a heavily discounted item to a crowd.

### 4.2 Scale and load model

| Dimension | Target | How to produce it |
|---|---|---|
| Users | 20M registered, about 15% daily active | `sdm gen users --count 20m --seed 42` |
| Products | 1M, 50 categories, log-normal price | `sdm gen products --count 1m --categories 50 --seed 42` |
| Orders | 100M historical, about 300M order lines | `sdm gen orders --count 100m --users 20m --user-skew zipf:1.1 --seed 42`; `sdm gen order-items --orders 100m --products 1m --items-per-order mean:3 --product-skew zipf:1.0 --seed 42` |
| Traffic | 5,000 rps peak, mixed | derived below |

Derivation of the rate, with assumptions stated: 20M users x 15% DAU x 40 requests per active user per day = 120M requests/day = about 1,390 rps average. A peak factor of 3.6 (assumption; evening peaks of 3x to 4x are typical for consumer traffic) gives 5,000 rps. Reproduce this in the calculator in section 8.

Request mix at peak (assumption; tune it, but keep it in `spec.md`):

| Operation | Share | rps | Consistency need |
|---|---|---|---|
| Browse category / product detail | 55% | 2,750 | stale up to 60 s acceptable |
| Search | 20% | 1,000 | stale up to 30 s acceptable |
| Cart read/modify | 12% | 600 | read-your-writes |
| Order history | 7% | 350 | read-your-writes for the latest order |
| Checkout (place order + payment) | 3% | 150 | strongly consistent stock, exactly-once charge effect |
| Seller/inventory updates | 3% | 150 | durable, propagates to search within 60 s |

Generate paths with `sdm gen trace --kind catalog --rate-per-sec 5000 --duration 10m --seed 42` and replay with `sdm load http --trace FILE`. For checkout and cart bodies, write a short generator in your language of choice (the trace gives method, path, body length; body content is your design) or use `--body-file` per scenario.

### 4.3 Required components

* Catalog service with a read-optimized path, search over title and category (Elasticsearch stack in `infra/compose/elasticsearch.yml` or Postgres full-text; justify the choice with a measurement).
* Cart (choose the store: Redis, or a table; justify with durability and cost).
* Order service with an order state machine (`pending -> paid -> shipped -> delivered`, plus `cancelled`, `refunded`) and idempotent placement.
* **Payment provider stub**: use `sdm backend` as the provider, with `latency_ms` lognormal, `error_rate` of 0.5%, and runtime fault changes via `POST /__admin/config`. Your service must tolerate its timeouts without double charging. The stub is not required to be idempotent; your integration must be (idempotency key in your own database before the call, reconcile unknown outcomes afterward).
* Inventory with strong no-oversell invariant.
* Asynchronous effects (email, search indexing, analytics) through a queue or log (`infra/compose/kafka.yml`), with the outbox pattern (module 08).

### 4.4 The flash sale scenario

At t = 60 s, one product with **500 units** becomes purchasable. For 30 s the arrival rate to that product's checkout is 2,000 rps (about 60,000 attempts, 120 attempts per unit) on top of the baseline load.

Mechanisms you must compare in the design doc (this is a hot-row problem, module 05 and 07):

| Approach | Mechanism | Throughput on one hot row (approximate, measure it) | Failure mode |
|---|---|---|---|
| Pessimistic row lock | `SELECT ... FOR UPDATE` then update | Serial: bounded by transaction duration; 1 ms critical section gives about 1,000/s at best | Lock queue grows; every checkout holds a connection while waiting; pool exhaustion and timeouts cascade into unrelated traffic |
| Atomic conditional update | `UPDATE stock SET n = n - 1 WHERE id = $1 AND n >= 1` and check rows affected | Same serialization on the row, but a very short critical section | Still a hot row; reservation must be released if payment fails |
| Sharded counter | split 500 into k sub-stocks | Near k x single row | A buyer may see "sold out" while another bucket holds units; needs rebalancing at the tail |
| Redis atomic decrement (Lua or `DECR`) as admission gate, DB as source of truth | gate admits at most 500 plus a safety margin of in-flight reservations | 50k-100k ops/s per instance (approximate; measure) | Gate and DB diverge after a Redis failover (asynchronous replication can lose the last writes): the DB conditional update must remain the final arbiter |
| Queue-based serialization | requests enqueue per SKU; one consumer decides | Bounded by consumer; excellent admission control | Latency for admitted buyers; need a fast "you are in the queue" response |

A strong answer layers them: reject early at the edge (rate limit, a cheap "sold out" flag once stock hits zero), admit with a gate, decide in the DB with the conditional update, and use reservations with TTL so abandoned payments return stock.

### 4.5 SLOs

| SLI | SLO | Window |
|---|---|---|
| Browse/product detail success and p99 | 99.95% non-5xx, p99 < 150 ms | 30 days |
| Search p99 | < 400 ms, 99.9% success | 30 days |
| Checkout success (excluding payment-provider declines) | 99.9%, p99 < 1.2 s | 30 days |
| Search index freshness after seller update | p99 < 60 s | continuous |
| Oversell | exactly 0 units | always |
| Duplicate charge effect | exactly 0 | always |

### 4.6 Acceptance tests

* **AT-M1 (no oversell)**: after the flash sale, `count(orders for sku) <= 500` and `stock >= 0`; sold units equal 500 if demand exceeded 500.
* **AT-M2 (idempotent checkout)**: replay the same checkout request 50 times concurrently with one idempotency key: exactly one order and one payment record.
* **AT-M3 (payment timeout)**: set the stub to `fail_mode: hang` for 60 s during checkout: no order is stuck in `pending` forever (a reconciler resolves it), and no customer is charged twice.
* **AT-M4 (baseline SLO)**: 10 minutes at the Level's rate with the mixed trace, SLOs of 4.5 met, using `--warmup 60s`.
* **AT-M5 (data integrity)**: after killing and restarting the primary database mid-run, `sdm util checksum` of orders matches the acknowledged-orders export from the client side (acknowledged equals durable).
* **AT-M6 (index freshness)**: update 10,000 products; measure the lag histogram until search reflects them.

### 4.7 Design questions you must answer in the doc

Where does the cart live and what happens to carts at a Redis failover? What is the shard key for orders (user id: cheap user history, expensive cross-user seller reports; order id: even spread, expensive history) and how do seller reports get served (CQRS read model or the OLAP pipeline of capstone 3)? How does the system degrade when search is down (browse by category from cache), when payment latency triples, and when the order database is read-only? What is the monthly cost at 5k rps?

Stretch: add a second region read path; replace polling reconciliation with provider webhooks and handle their duplicates and reordering.

## 5. Capstone 2: Real-time chat and presence

### 5.1 Product statement

Users hold a persistent connection, join rooms (1:1, group, large channels), send messages, see delivery and read state, and see presence (online/offline) of contacts. The target product scale is **1M concurrent connections**; you will demonstrate a scaled-down slice and extrapolate.

### 5.2 Target model (the numbers you extrapolate to)

| Quantity | Value | Basis |
|---|---|---|
| Concurrent connections | 1,000,000 | target |
| Messages sent | 1 per connected user per minute average = 16,700 msg/s | assumption |
| Room size | zipf distributed; mean 20 online recipients per message | `sdm gen messages --room-skew zipf:1.2`; assumption |
| Deliveries | 16,700 x 20 = 333,000 deliveries/s | derived |
| Presence heartbeat | every 30 s per client = 33,300 heartbeats/s; presence TTL 90 s (3 missed beats) | design choice |
| Presence fan-out | status change delivered to online contacts, mean 50 contacts, 5% of users change state per minute: 1M x 0.05 / 60 x 50 = about 41,700 notifications/s | assumption |
| Memory per connection | 10-50 KB kernel plus user space depending on buffers and TLS state (approximate; measure) | 1M x 30 KB = about 30 GB across the fleet |

Per gateway node: if one node comfortably holds 100k connections at your measured memory and CPU per connection, you need 10 gateways plus headroom, N+2 for rolling restarts and a node loss.

### 5.3 What the laptop can show

1. **Connection scaling**: `sdm load tcp --addr HOST:PORT --payload-file F` against your gateway at 1k, 2k, 5k, 10k, 20k and more connections. Record RSS per connection, CPU, and open file descriptors. You must raise `ulimit -n`. Load generator and server on one machine share the 65,535 ephemeral-port limit per (source IP, destination IP, destination port); listen on several ports (for example 9001-9004) to exceed it. Docker Desktop on macOS and Windows runs inside a VM with its own limits: measure inside it, and say so.
2. **Message path**: replay `sdm gen messages --rooms 10000 --users 200000 --room-skew zipf:1.2 --count 5m --seed 42` into the sender API and measure end-to-end delivery latency (send timestamp to receiver socket write) as a histogram. Do not trust it unless clocks are the same host.
3. **Fan-out cost**: measure CPU per delivery for room sizes 2, 20, 200, 2,000. The result is a curve, not a constant; very large rooms need a different path (batching, per-room worker, or pull-on-read).
4. **Presence storm**: heartbeats from 20k simulated clients at 30 s period; kill 30% of them silently (no FIN) and measure the time until presence flips. That time is bounded by TTL plus the sweep interval.
5. **Reconnect storm**: kill a gateway holding 10k connections and measure the time to full recovery when all clients reconnect at once versus with jittered exponential backoff. The uncontrolled version overloads authentication and the session store.

### 5.4 Design choices to defend

| Decision | Options | Notes |
|---|---|---|
| Gateway to backend routing | Gateway publishes to a log keyed by room; per-room consumers push to gateways; or direct pub/sub | A log gives replay and ordering per room; pub/sub is cheaper but loses messages on subscriber restart |
| Ordering | Per-room sequence numbers from a single writer per room | Global ordering is neither needed nor affordable; state the unit of ordering |
| Delivery semantics | At-least-once with client-side dedupe by message id | Exactly-once delivery is not available; exactly-once effect through ids |
| Presence store | In-memory with TTL (Redis keys with expiry or in-process) | Presence is soft state: losing it must self-heal within one heartbeat period |
| Offline delivery | Durable per-user inbox with sync cursor | The cursor design makes reconnects cheap: "give me everything after seq N" |
| Message persistence | Wide-column or sharded SQL keyed by (room, seq) | Time-ordered range reads by room; `infra/compose/cassandra.yml` is available |

### 5.5 SLOs and acceptance tests

| SLI | SLO |
|---|---|
| Message delivery to online recipient | p99 < 300 ms within a room of 20 (same host), p999 < 1 s |
| Message durability | 0 acknowledged messages lost, including when one gateway or storage node dies |
| Ordering | within a room, receivers observe increasing sequence numbers with no gaps after sync |
| Presence accuracy | stale presence (shown online when gone) corrected within 100 s (TTL plus sweep) |
| Reconnect | 95% of clients of a failed gateway reconnected within 30 s; no auth/session-store saturation |

* **AT-C1 (no loss)**: send 1M messages through the system while killing one gateway and one storage node. Every acknowledged message id appears exactly once in the recipient's synced history (duplicates from retry are deduped by id).
* **AT-C2 (order)**: for each room, the sequence observed by a recipient is strictly increasing and gap-free after sync.
* **AT-C3 (presence)**: after abrupt disconnection of N clients, presence flips within the SLO.
* **AT-C4 (reconnect)**: the reconnect storm scenario meets the SLO with jittered backoff in the client; the report must show the same scenario without jitter and the auth request rate peak for each.
* **AT-C5 (extrapolation)**: `RESULTS.md` contains the section 3.3 table (at least 4 scales per resource), the predicted gateway count for 1M connections with the uncertainty factor, and the resource that binds first.

## 6. Capstone 3: Event-driven analytics platform

### 6.1 Product statement

Ingest clickstream events from many producers, process them as a stream (sessionize, aggregate, enrich), and serve interactive analytics from an OLAP store. The correctness requirement is **exactly-once effect**: the numbers in the analytical store equal what the input contains, with no loss and no duplicates, despite crashes, retries and redeliveries. The delivery layer is at-least-once; you build the effect.

```mermaid
flowchart LR
  P[Producers: sdm gen events] --> I[Ingest API: validate, assign event_id, batch]
  I --> K[(Log: Redpanda topic, partitioned by user_id)]
  K --> S[Stream processor: dedupe, window, enrich]
  S --> O[(OLAP: ClickHouse)]
  K --> DLQ[(Dead-letter topic)]
  S --> DLQ
  O --> Q[Query API + dashboards]
  K -.replay.-> S
```

### 6.2 Scale and load model

| Dimension | Target |
|---|---|
| Event stream | `sdm gen events --count 100m --rate-per-sec 20000 --burst "at=10m,len=60s,x=10" --seed 42` (20k events/s sustained, 200k/s burst for 60 s) |
| Stored | 100M events at L1-L2 (about 100 bytes per row raw, 10-15 GB before columnar compression; compression ratios of 5x to 10x are common on this shape of data, measure yours) |
| Freshness | event visible to queries p99 < 10 s |
| Queries | 20 dashboard queries (counts by country, funnel by device, p99 latency per page, active users per 5 min), 50 concurrent |

The generated rows have no unique id. Your ingest tier must assign a deterministic `event_id` (for example producer id plus a per-producer sequence, or the log's partition and offset assigned at first durable append). The duplicate-detection design depends on this choice; document why.

### 6.3 The exactly-once-effect problem

Duplicates enter at four places: a producer retries after a lost ack, the processor crashes after writing to the sink but before committing its input position, a consumer-group rebalance replays a range, and an operator replays from the log to fix a bug. Mechanisms:

| Mechanism | Idea | Cost / limit |
|---|---|---|
| Idempotent producer | Broker dedupes retried batches per producer and partition (Kafka KIP-98; Redpanda implements the Kafka API) | Only covers producer-to-log; not log-to-sink |
| Transactional read-process-write | Output records and consumer offsets commit atomically (Kafka transactions) | Only when the sink is the same log; ClickHouse is not a participant |
| Idempotent sink keyed by `event_id` | A repeated write is a no-op or collapses | ClickHouse `ReplacingMergeTree` dedupes **eventually at merge time**, not at insert, so queries may double count unless you use `FINAL` or `argMax`; acceptable only if the SLO says so |
| Deterministic batches plus sink-side insert dedup | Retries re-send the identical block (same rows, same order); the sink recognizes the block hash | Requires the processor to replay identical batch boundaries after a crash |
| Offsets stored in the sink | Write `(partition, last_offset)` in the same atomic unit as the data, resume from it | Needs a sink with a transaction covering both; with ClickHouse, write offset rows in a table and design batches as the unit of idempotence |
| Staging plus atomic swap | Land a batch in a staging partition, then move/attach it atomically keyed by batch id | Batch latency; operational complexity |

Choose one primary mechanism and one verification. A defensible design is: the processor writes batches whose identity is `(topic, partition, first_offset, last_offset)`, records the batch in a ledger table after the data lands, and on restart re-derives the **same** batch boundaries from the ledger (or deduplicates with an insert-dedup token tied to the batch id). The weak point is the window between data landing and ledger write; your design doc must show how the retry reaches the same state.

**Verification, not belief.** The identity claim is checked by a **reconciliation job**: per hour and country, compare the count and `sdm util checksum` of the source events (replayed from the log, or from the generator output with the same seed) against the OLAP table. Count equality catches duplicates and losses that an XOR checksum can mask (an XOR of a row appearing twice cancels itself, so a duplicate is detectable but a pair of unrelated offsetting errors is not); use both.

### 6.4 Event time, late data and watermarks

Aggregations by event time need a watermark: the processor's estimate that no events earlier than T will arrive. Choose an allowed lateness (say 2 minutes), emit windows when the watermark passes, and decide what to do with events later than that: drop with a metric, route to a corrections table, or reprocess the window. State the decision and measure the late fraction; the generator offers `--burst` but not explicit lateness, so introduce lateness in your own producer shim (hold 1% of events for a random 0 to 5 minutes) and log how many fall behind the watermark. Streaming semantics are covered in module 14; Akidau et al., "The Dataflow Model" (2015), is the reference.

### 6.5 Schema evolution and poison messages

Add a field to the event schema mid-run (producers upgrade gradually) with no downtime: consumers must accept old and new versions (backward and forward compatibility rules from module 11). Inject 0.1% malformed records: the stream must not halt; bad records go to a dead-letter topic with the reason and original coordinates, and you must be able to fix and replay them. A single poison record that blocks a partition forever is the classic failure.

### 6.6 SLOs and acceptance tests

| SLI | SLO |
|---|---|
| Ingest availability | 99.95% of valid batches acknowledged; ack means durable in the log (replicated or fsync policy stated) |
| End-to-end freshness | p99 < 10 s at 20k eps; recovers to < 10 s within 5 min after the 200k eps burst |
| Correctness | reconciliation difference = 0 rows, 0 duplicates, in every scenario below |
| Query latency | the 20 dashboard queries p99 < 1 s on 100M rows with 50 concurrent |
| Poison handling | 100% of malformed records land in DLQ; zero stalls longer than 10 s |

* **AT-A1 (crash mid-batch)**: `kill -9` the processor five times at random points during a 10-minute run; reconciliation passes.
* **AT-A2 (sink outage)**: stop the OLAP store for 3 minutes (consumer lag grows); on restart, lag drains and reconciliation passes. Report max lag and drain time; predict the drain time as `lag / (capacity - arrival_rate)` first.
* **AT-A3 (replay)**: reset consumer offsets to the beginning and reprocess 10M events into the same table; the table is unchanged.
* **AT-A4 (burst)**: 10x burst for 60 s; ingest sheds or buffers per your policy (document: 429 with `Retry-After`, or accept into the log), and loses nothing it acknowledged.
* **AT-A5 (poison and schema)**: section 6.5 conditions hold.
* **AT-A6 (duplicate producers)**: run two producers sending the same events (simulated retry storm); table counts equal the distinct set.

Stretch: backfill 30 days of history while serving live traffic, with isolation so backfill cannot starve live ingest (separate consumer group, quota, and priority).

## 7. Capstone 4: Resilience gauntlet

### 7.1 Rules

Take the best of capstones 1 to 3 (the one you can most confidently run under load; the marketplace is the richest). Run it at its Level-1 baseline load and execute a **fixed schedule of ten failure scenarios** from one script, 90 to 120 minutes total. Before the run, write for each scenario: hypothesis (what the user sees), predicted TTD, TTM, impact (error rate, latency), and data-loss window. Between scenarios, 5 minutes of recovery and verification.

Per scenario you record: **TTD** (fault start to alert fires or on-call would know), **TTM** (fault start to user impact below SLO threshold), **TTR** (fault clear to full steady state), **error-budget burn** (bad requests over the scenario), **data loss and duplication** (checksum and invariant verification), and **surprise** (what the hypothesis missed).

### 7.2 The ten scenarios

| # | Scenario | Injection (tools in the contract and infra) | Expected mechanism to survive | Verification |
|---|---|---|---|---|
| 1 | Node loss | `docker kill` one app node; later a DB replica; later the broker | LB health checks eject; N+1 capacity; client retries with budgets | error rate during detection window; no 5xx after ejection; capacity left is less than 80% utilized |
| 2 | Network partition | `POST /faults {"partition": true}` on `sdm proxy` between app and primary DB, then between app and cache | Timeouts shorter than caller deadline, breakers, stale-cache serving | no thread/connection pool exhaustion; recovery without restart; no split-brain writes |
| 3 | Slow disk | throttle the DB container's disk (for example `docker run --device-write-bps`; availability of throttling on Docker Desktop varies, so state the method used, or approximate with a DB-side stall such as heavy `fsync` load from `pgbench -c 32 -N` on the same volume) | WAL fsync latency rises; commit p99 spikes; pool and queue limits; load shedding of non-critical work | queue depth bounded; checkout degrades before browse; no unbounded memory |
| 4 | Replica lag | on a streaming replica, `SELECT pg_wal_replay_pause();` for 120 s under write load, then `pg_wal_replay_resume()`; or `sdm proxy` with `bandwidth_kbps` on the replication link | Routing: read-your-writes reads from primary or lag-aware routing | stale-read rate measured; no user sees their order missing; lag alert fires |
| 5 | Thundering herd | `redis-cli FLUSHALL` at peak plus `sdm load http --rps-profile "0s:5000,5s:15000,20s:5000"` | request coalescing (single-flight), jittered TTLs, stale-while-revalidate, admission control | DB QPS stays under its saturation point; p99 recovers within 60 s |
| 6 | Poison message | produce a record that crashes the consumer's deserializer on every attempt | bounded retries, DLQ, per-key isolation | partition not blocked more than the stated max; DLQ record has coordinates; replay after fix works |
| 7 | DNS failure | make a dependency name unresolvable: stop the resolver service in your compose network, or remove the service alias and recreate the app with a cache TTL test | clients cache resolutions with sensible TTL, keep serving on last-known-good addresses, do not crash on resolution error | existing connections unaffected; new-connection failures bounded; recovery without restart. Also verify behaviour when the resolver returns the old IP after a failover (stale DNS) |
| 8 | Certificate expiry (simulated) | issue a certificate valid for 10 minutes with `openssl` (for example `openssl ca ... -startdate ... -enddate ...` or a short `-days` on a test CA for a day-scale test plus system clock offset inside a container), terminate TLS on HAProxy or nginx with it, and let it expire under load | monitoring of days-to-expiry, auto-renewal, graceful reload; or rehearsed manual rotation | alert fired before expiry; the failure of the unalerted path measured: 100% of new handshakes fail while established connections continue until closed |
| 9 | Region loss (simulated) | two compose projects as regions with an `sdm proxy` between them for replication traffic; stop one project completely | failover with defined RPO/RTO; DNS or LB redirects; data reconciled on return | RPO measured as the number of acknowledged writes missing in the surviving region; RTO from first failed probe to SLO restored; no write accepted by both sides for the same entity |
| 10 | Bad deploy | change a backend via `POST /__admin/config` to `error_rate: 0.3`, `latency_ms` regression, or `fail_mode: crash_after:100` on the "new version" nodes; a schema migration that is incompatible with old code | canary or weighted rollout, automatic rollback on SLO burn, expand/contract migrations | affected users bounded by canary percentage; rollback time; no data corruption |

Notes on honesty. Scenario 3 (slow disk) and scenario 7 (DNS) cannot be injected with `sdm` alone; the table names substitutes and your report must state which. Scenario 9 is a rehearsal on one machine: it tests the procedure, not geographic latency. Scenario 8 does not require a real public CA: the test is whether your system notices and handles expiry.

### 7.3 Scheduling and scoring

Run order matters: do not run scenarios that leave scar tissue (6, 9, 10) before the ones whose baseline they would alter. Recommended: 1, 4, 2, 5, 3, 7, 8, 6, 10, 9, with a full reconciliation of data after each.

| Dimension | Points per scenario (10 each, 100 total) |
|---|---|
| Hypothesis written beforehand, specific and numeric | 2 |
| Detected by an alert (not by you watching) | 2 |
| User impact within hypothesis (or the surprise is explained) | 2 |
| No data loss/duplication beyond the stated window | 2 |
| Runbook step or code/config fix produced for each gap found | 2 |

Pass at 70. The valuable output is the findings list: the gauntlet is designed so that you fail at least three scenarios on the first run. Fix, re-run those scenarios only, and keep both runs in `results/`.

## 8. Capacity calculator (Rust)

Section 4.2 derived 5,000 rps by hand. This small calculator reproduces that and sizes the application tier for N-1 failure-domain survival. Assumptions are inputs, not constants: replace them with numbers you measured in your own run. Run it before building and compare with measured saturation.

```rust
struct Load {
    users: f64,
    dau_fraction: f64,
    reqs_per_dau_day: f64,
    peak_factor: f64,
}

struct Node {
    cpu_ms_per_req: f64,
    cores: f64,
    target_util: f64,
}

fn peak_rps(l: &Load) -> f64 {
    l.users * l.dau_fraction * l.reqs_per_dau_day / 86_400.0 * l.peak_factor
}

/// Nodes so that losing one of `domains` equal failure domains still leaves
/// the fleet at or below `target_util`.
fn nodes_needed(rps: f64, n: &Node, domains: u32) -> u32 {
    let per_node_rps = n.cores * n.target_util * 1000.0 / n.cpu_ms_per_req;
    let base = (rps / per_node_rps).ceil();
    let d = domains as f64;
    let survivable = if domains > 1 { base * d / (d - 1.0) } else { base };
    survivable.ceil() as u32
}

fn main() {
    let load = Load { users: 20e6, dau_fraction: 0.15, reqs_per_dau_day: 40.0, peak_factor: 3.6 };
    let node = Node { cpu_ms_per_req: 4.0, cores: 8.0, target_util: 0.6 };
    let rps = peak_rps(&load);
    println!("peak rps ~ {rps:.0}");
    for d in [1, 2, 3] {
        println!("domains={d}: nodes={}", nodes_needed(rps, &node, d));
    }
}
```

Output: peak about 5,000 rps; 5 nodes with no redundancy; 10 nodes with 2 domains (half the fleet may vanish); 8 nodes with 3 domains. The non-obvious result is that three zones are cheaper than two for the same survivability (overhead 1/(d-1): 100% for two domains, 50% for three, 33% for four). The same formula applies to storage replication placement and to broker counts. It ignores the database, which usually binds first: size the primary by write rate (about 150 checkout transactions/s, each with several statements) and working-set memory, not by this formula.

## 9. How to run a design review

### 9.1 Roles and format

A review has an **author**, a **driver** (reviewer who owns the checklist and the clock), 1 to 3 **reviewers** with different expertise (data, operations, security), and a **scribe**. Reading the document silently for 15 minutes at the start beats presentation: authors skip what they find obvious, which is where flaws live. Then 45 minutes of questions, ordered by the checklist; end with decisions and owners.

Outputs: a list of **blocking** concerns (must change or be explicitly accepted by a named owner), **non-blocking** suggestions, **open questions** with an owner and date, and a decision recorded as an ADR.

For self-study, you are all roles: review your own capstone design one week after writing it, reading it cold, and use `templates/review-checklist.md` as the base list.

### 9.2 The ten-point checklist

| # | Lens | Questions that must have written answers |
|---|---|---|
| 1 | Requirements traceability | Every requirement maps to a mechanism; every mechanism maps to a requirement. Which requirements are unstated (consistency, retention, regions, tenancy)? What is out of scope, explicitly? |
| 2 | SPOFs | Remove each box and each link in the diagram in turn. What breaks? Include the less visible ones: DNS, the CA, the secrets store, the deploy pipeline, a single leader, a shared queue, a human |
| 3 | Data loss windows | For each datastore: durability (fsync, replica ack), RPO, backups with a tested restore, what an acknowledged write promises |
| 4 | Consistency choices | Per operation: read-your-writes, monotonic reads, linearizability needed? Where can two writers conflict, and what resolves it? |
| 5 | Failure domains | What shares fate: host, rack, zone, region, library version, config source, certificate, quota, deployment? Blast radius of one bad request, one bad tenant, one bad deploy |
| 6 | Capacity | Peak, burst and growth numbers; headroom; saturation point of the first bottleneck; behaviour past it (shed, queue, collapse); N-1 capacity |
| 7 | Cost | Monthly estimate by component; the top cost driver; cost per request or per user; what scales with data versus traffic |
| 8 | Security | Trust boundaries, authN/Z per hop, secrets, tenant isolation, PII locations, audit, abuse cases (module 13) |
| 9 | Operability | SLIs and alerts per SLO; dashboards; runbooks for the top failures; deploy and rollback; on-call burden; debugging a single request end to end |
| 10 | Migration | How do we get from the current system to this one without downtime: dual writes, backfill, verification, cutover, rollback; and the next migration after this one |

### 9.3 Reviewer behavior

* Ask questions that expose a decision rather than propose a solution ("what happens to in-flight requests when this node is removed?").
* Separate **correctness** (blocking) from **taste** (non-blocking). Label each.
* Ask for numbers when you hear adjectives: "fast", "large", "rarely", "highly available".
* Check that the design handles its **own success**: 10x users, 10x data.
* Look for **the missing alternative**: if the doc considered one option, the decision was not made, it was assumed.

## 10. Thirty design-review questions with model answers

Answers are what a strong author gives, abbreviated. Weak answers are usually the ones that omit the number or the mechanism.

**Requirements**

1. *Which requirement is the hardest to satisfy, and what did you do about it?* Name the one that dominates (for example a checkout invariant of zero oversell at 2,000 rps on one row), show the mechanism in section X, and state the cost it imposes elsewhere.
2. *What did you decide not to support?* Explicit non-goals with reasons (for example no cross-region writes in v1, because it would force a consensus or conflict-resolution layer that the 99.9% SLO does not need).
3. *How does the design change if traffic is 10x or the data 100x?* Name the first component to break, its limit, and the change (shard key, partition count, cache tier), with the migration path.

**SPOFs**

4. *What is the single point of failure?* Every system has some: the answer lists them, with the mitigation or the accepted risk and its probability and impact (for example a single-region primary: accepted, RTO 30 minutes from restore).
5. *The leader dies; walk me through it.* Detection time (heartbeat interval x missed beats), election or promotion step, what clients see during it, how in-flight writes resolve, and the fencing mechanism that prevents the old leader acting (a fencing token or term number, not a timeout hope).
6. *What depends on the control plane being up, at runtime?* A data plane that continues without the control plane (cached config, last-known-good) versus one that fails closed; name which and why.

**Data loss**

7. *When you return success, what has been persisted, where?* Precisely: written to the WAL, fsynced on the primary, acknowledged by one synchronous replica or none. With async replication, the loss window on primary loss equals replication lag at that moment (seconds, measured).
8. *How do you know your backup works?* Scheduled restore test into a scratch environment with checksum comparison and measured restore time; the RTO is the measured number, not a guess. Backup untested equals backup absent.
9. *A bug wrote bad data for 3 hours. How do you recover?* Immutable event log or point-in-time recovery to before the bug, replay of corrected logic, and reconciliation; plus what you do about downstream copies (search, caches, OLAP).

**Consistency**

10. *Which operations need strong consistency, and which do not?* A table per operation with the required guarantee; strong only on the narrow invariant (stock, balance, uniqueness), eventual elsewhere, with the staleness bound stated.
11. *A user writes and immediately reads from a replica. What happens?* Possible stale read; fix by routing to primary for a window after write, by session tokens carrying the commit position, or by lag-aware routing; cost is primary load.
12. *Two regions accept writes for the same entity. What now?* Either partition ownership (each entity has a home region), or conflict resolution (last-write-wins loses data and depends on clocks; CRDTs or application merge for specific types), or avoid by design. Name which and the data-loss consequence.
13. *Where do you use distributed transactions, and why not two-phase commit?* Prefer a saga or an outbox with idempotent steps; 2PC blocks on coordinator failure and couples availability of all participants; if used, scope it to one datastore.

**Failure domains**

14. *What happens when a dependency is slow, not down?* The harder case: timeouts, deadline propagation, bulkheads, circuit breaking, concurrency limits; show the thread/connection arithmetic (concurrency = rate x latency, so a 10x latency increase needs 10x concurrent slots or sheds load).
15. *How do retries behave across layers?* With three layers each retrying 3 times, amplification is up to 27x. Retry only at one layer, with a budget (for example at most 10% extra requests), exponential backoff with jitter, and idempotent operations.
16. *What is the blast radius of one bad deploy / one noisy tenant?* Cells or partitions, canaries at 1% to 5%, per-tenant quotas and bulkheads; the number of users affected in the worst case.

**Capacity**

17. *Where does it saturate first?* The component, the resource (CPU, IO, connections, lock), the load in rps, derived from measurement, and the metric that tells you you are at 70% of it.
18. *What happens beyond saturation?* Graceful: bounded queues, reject with 429/503 and `Retry-After`, priority shedding (keep checkout, drop recommendations). Ungraceful: unbounded queues, latency grows without limit, goodput falls to zero (metastable).
19. *How did you size the cache, and what if it is cold?* Size from a hit-ratio curve against the real key distribution; model the miss load on the database at 0% hit ratio; plan warming, and request coalescing so cold start does not stampede.

**Cost**

20. *What are the top three cost drivers?* Typically compute, cross-zone and egress traffic, and storage with replication and retention; give approximate monthly amounts and the knob for each (tiering, compression, sampling, retention).
21. *What would you cut to run at half the budget?* A ranked list of degradations with their user impact; shows you understand which requirements are load-bearing.

**Security**

22. *What are the trust boundaries and what crosses them?* Draw them on the diagram; each crossing has authentication, authorization, validation and rate limiting; internal services do not trust the network.
23. *How are tenants isolated?* Shared schema with a tenant id and row-level policy, schema per tenant, or database per tenant; the trade-off is isolation strength against operational cost; plus noisy-neighbor controls (quotas).
24. *Where is PII, and how is it deleted?* An inventory of copies (primary, replicas, backups, logs, search, OLAP, caches); a deletion path that reaches all of them, or crypto-shredding with per-user keys; the retention clock for backups.

**Operability**

25. *How will you know it is broken before users tell you?* SLO burn-rate alerts (for example 14.4x over 1 hour for fast burn on a 30-day 99.9% SLO consumes 2% of budget), synthetic probes, and a dashboard that shows saturation, errors and latency per dependency.
26. *Walk through diagnosing a slow request.* A trace id from the response header, spans per hop, the longest span; correlate with logs by trace id; check saturation on that component. If this walkthrough is impossible, the design is not observable.
27. *How is it deployed and rolled back?* Progressive delivery with automatic rollback on SLO burn; schema migrations in expand, migrate, contract steps so that code and schema roll back independently.

**Migration**

28. *How do you migrate the data with no downtime?* Dual-write or change-data-capture into the new store, backfill with a consistent snapshot, continuous verification (counts and checksums), shadow reads, cutover by percentage, keep the old path until verified, plan the rollback.
29. *How do you change the shard key later?* You mostly do not: resharding is a migration project. Reduce risk by choosing a key with a high cardinality and even distribution, adding a directory/indirection layer, and using many more logical shards than nodes (for example 1,024 logical shards on 8 nodes) so that rebalancing moves whole shards.
30. *What is the next migration this design makes hard?* The honest answer names a lock-in (a proprietary API, a shard key, a schema embedded in clients) and the cost of leaving it.

## 11. Timed design prompts and grading rubrics

### 11.1 Format (45-60 minutes)

| Minutes (of 45) | Phase | Output |
|---|---|---|
| 0-5 | Requirements and scope | functional list, non-functional targets, explicit non-goals, clarifying questions asked |
| 5-10 | Estimation | rps, storage, bandwidth, node counts: stated assumptions, a few lines of arithmetic |
| 10-15 | API and data model | main endpoints, entities, keys, indexes |
| 15-30 | Architecture | diagram, data flow for the 2 critical paths, component choices with reasons |
| 30-40 | Deep dive | the hardest part: hot spot, consistency, failure of one component, scaling step |
| 40-45 | Wrap-up | trade-offs, what you would monitor, what you would build next |

With 60 minutes, extend the deep dive to 20 minutes and add a second failure scenario.

### 11.2 Twenty prompts

Each prompt gives a scale and a constraint that forces a trade-off. "Must hit" lists what a good answer contains.

| # | Prompt (scale, twist) | Must hit |
|---|---|---|
| 1 | Rate limiter as a shared service: 1M clients, 500k checks/s, limit accuracy within 5%, must fail open | token bucket vs sliding window counters, Redis atomicity, local pre-aggregation, fail-open policy, clock independence |
| 2 | URL shortener with click analytics: 100M new/month, 10:1 to 100:1 read ratio, 10 ms redirect p99 | id generation, cache sizing, analytics off the hot path, hot key, custom alias collisions |
| 3 | News feed: 300M users, celebrity accounts with 50M followers | fan-out on write vs read, hybrid, ranking, hot partition, backfill for new followers |
| 4 | Chat for 50M DAU, group rooms up to 10k | connection gateways, per-room ordering, offline inbox, presence cost, large-room fan-out |
| 5 | Notification system: 1B/day across push, email, SMS | queues per channel, retries and dedupe, user preferences, rate limits per provider, priority lanes |
| 6 | Ride dispatch: 1M drivers sending location every 4 s | write rate (250k/s), geo index (geohash/S2/H3 family), matching latency, hot cities, location is soft state |
| 7 | Payment ledger: double-entry, no money lost, audits | immutable entries, idempotency keys, reconciliation, isolation level, sharding by account with cross-account transfers |
| 8 | File sync (Dropbox-like): 500M users, 10 PB | chunking, content-addressed dedupe, metadata vs blob split, sync protocol, conflict resolution |
| 9 | Video upload and streaming: 500 hours uploaded per minute | resumable upload, transcode pipeline queue, adaptive bitrate, CDN fill cost, storage tiering |
| 10 | Distributed job scheduler: 10M scheduled jobs, at-least-once with minimal duplicates | time-bucketed partitions, leasing, heartbeat, idempotency, thundering minute boundary, poison jobs |
| 11 | Typeahead: 10k qps peak, p99 50 ms, updated hourly | trie vs prefix index, top-k precompute, caching, offline pipeline, personalization boundary |
| 12 | Distributed cache service: 1M ops/s, 10 TB | consistent hashing with vnodes, replication, hot keys, eviction, rebalancing cost, client vs proxy routing |
| 13 | Ticketing: 50k seats, 1M users arrive at once | virtual waiting room, reservation holds with TTL, no double-sell, fairness, bot abuse |
| 14 | Metrics and alerting platform: 10M series, 1M samples/s | TSDB layout, cardinality limits, downsampling, alert evaluation freshness, multi-tenancy |
| 15 | Web crawler: 1B pages/month, politeness | frontier priority and politeness queues, dedupe (URL normalization, content hash), DNS, robots.txt, trap detection |
| 16 | Collaborative document editing: 100 editors per doc, 10M docs | OT vs CRDT, per-doc single sequencer, persistence snapshots plus log, presence, offline merge |
| 17 | Multi-tenant SaaS API platform: 10k tenants, one has 100x the traffic | tenant quotas, per-tenant isolation tiers, noisy neighbor, shuffle sharding, billing metering |
| 18 | Feature flag service: 10k servers evaluating 1M flags | push vs poll, local evaluation with cached rules, consistency window, fail-safe defaults, auditing |
| 19 | Real-time leaderboard: 100M players, top-k and own rank | sorted sets, sharded top-k merge, approximate rank for the tail, write amplification, daily/weekly windows |
| 20 | Migrate a 20 TB monolithic Postgres to a sharded fleet with zero downtime | shard key, CDC or dual-write, backfill and verification, cross-shard queries, cutover and rollback, ID generation |

### 11.3 Grading rubric

Score each dimension 0-4 using the anchors, multiply by weight, and sum to a percentage (maximum 4.0 x 100 = 400 divided by 4).

| Score | Anchor |
|---|---|
| 0 | Absent |
| 1 | Named but wrong or generic ("use a cache") |
| 2 | Correct but unquantified or unjustified; one option considered |
| 3 | Quantified, justified, with an alternative and a reason for rejecting it |
| 4 | Staff: identifies the constraint that dominates, shows the number that proves it, states what would change the decision, and anticipates the follow-up |

| Dimension | Weight | What 3-4 looks like |
|---|---|---|
| Requirements | 10 | Separates functional from non-functional, quantifies SLOs and consistency needs, declares non-goals, confirms before designing |
| Estimation | 15 | Assumptions stated, arithmetic visible and within 3x of reference, converts to node counts and storage, finds the bottleneck resource |
| Data model | 15 | Entities, keys and access patterns; indexes justified; partition key with skew analysis; a note on growth and retention |
| Architecture | 20 | Clear diagram and flows for the critical paths; components justified by requirements; right level of detail; no unexplained boxes |
| Trade-offs | 15 | At least two real alternatives for each major decision, with costs on both sides; says when the decision flips |
| Failure handling | 15 | Failure of each component, a dependency being slow, overload behavior, data-loss window, recovery |
| Communication | 10 | Structured, signposted, time-boxed, invites correction, handles interruptions, summarizes |

Weighted score = sum(score x weight) / 4. Interpretation: below 50 not ready; 50-69 senior-capable with gaps; 70-84 strong; 85+ staff-level performance. Grade yourself within an hour of the session from the recording or notes, and record dimension scores in `PROGRESS.md`; a trend across 20 prompts is informative, one score is not.

## 12. Mock-interview protocol

**Solo.** Pick a prompt at random (roll against the table). Set a 45-minute timer. Talk aloud and record audio, or write on a single sheet. Do not look anything up. After the timer, spend 15 minutes grading with section 11.3 against your recording; the usual finding is that your estimation was skipped or your failure handling came in the last two minutes. Next, spend 30 minutes producing the reference design with notes allowed, and diff.

**Pairs.** One candidate, one interviewer. The interviewer has the prompt, the "must hit" list and 6 prepared follow-ups. Interviewer rules:

1. Answer clarifying questions with numbers the candidate can use; say "your call" when the candidate should decide, and note whether they do.
2. Do not help early. At the minute-30 mark, push on the weakest area with one of: "what if this node dies", "10x the load", "this must be strongly consistent", "cost is capped at half".
3. Take notes against the rubric in real time; write down three things done well and three missed, with quotes.
4. Give feedback immediately: scores, then the one change that would add the most.

**Group of three** adds an observer who only times and records phase boundaries. Rotate roles per round.

**Cadence.** Two prompts per week for 10 weeks. Repeat any prompt scoring under 60 after one week. Do at least 3 with a person other than yourself.

**Calibration.** Interviewers differ; what stays constant is the gap between candidates who state numbers and those who do not, and between those who volunteer failure modes and those prompted for them.

## 13. Presenting trade-offs

A trade-off is a statement with five parts: **the options, the criterion, the evidence, the choice, and the condition under which it flips.** Reasoning that lacks the last part is a preference.

Template:

> We need X (criterion with number). Option A gives P at cost Q; option B gives P' at cost Q'. At our scale (number), A's Q is (acceptable/unacceptable) because (measurement). We choose A. If Y exceeds Z, we revisit.

Example: "We shard orders by `user_id`. Order history, 7% of traffic, is a single-shard query; seller reports (under 1% of traffic, tolerant of 15-minute staleness) are served from the OLAP store, so cross-shard scatter-gather never sits on a user-facing path. Sharding by `order_id` would spread writes more evenly but turn order history into a 16-shard scatter-gather, multiplying its tail latency (p99 of the max of 16 calls is roughly the p99.94 of one). If a single user's order rate ever exceeds one shard's headroom, we revisit."

Presentation rules:

* Lead with the conclusion, then the evidence.
* Put **the rejected alternative and why** in the document, not just the winner.
* Show costs in the same unit as benefits (ms, dollars, engineer-weeks, probability of data loss per year).
* Distinguish **reversible** from **irreversible** decisions (a shard key, a public API, a wire format versus a cache TTL); spend review time proportional to irreversibility.
* Draw one diagram per question, not one diagram per document.
* Mark confidence: measured, derived, assumed. A reader can calibrate your numbers.

## 14. ADRs and RFCs

### 14.1 ADR (Architecture Decision Record)

Short (one page), immutable once accepted, superseded rather than edited. Use `templates/adr.md`. Format popularized by Michael Nygard ("Documenting Architecture Decisions", 2011). Sections: Title and number, Status (proposed, accepted, superseded by NNNN), Context (forces, constraints, numbers), Decision (one sentence, active voice), Alternatives considered (with reasons for rejection), Consequences (positive, negative, follow-up work), and Revisit trigger.

Good ADR topics: the shard key; the consistency level of an operation; the choice of broker; the queue vs log decision; a deliberate SPOF. Poor ADR topics: formatting conventions, anything reversible in a day.

### 14.2 RFC (design proposal)

Longer, collaborative, with a review period. It exists to build agreement and surface objections **before** the cost of change is high. Structure: Summary, Motivation (the problem, with data), Goals and non-goals, Proposal (design with diagrams), Alternatives (at least two serious ones), Risks and failure analysis, Migration and rollout, Testing and verification plan, Cost, Open questions, Decision log. `templates/design-doc.md` is the working template.

| | ADR | RFC |
|---|---|---|
| Purpose | Record a decision | Make and socialize a decision |
| Length | 1 page | 3-15 pages |
| Audience | future maintainers | stakeholders, reviewers, adjacent teams |
| Lifecycle | immutable after accept | iterates until approved, then yields ADRs |
| Review | light | explicit review, comments resolved, sign-off |

Staff-level practice: write the RFC when a decision crosses team boundaries or is hard to reverse; split an RFC into an ADR per decision when it is approved; do not let an RFC grow beyond what a reviewer will read in one sitting. In the capstone, the design doc is the RFC and each major choice gets an ADR.

## 15. Common mistakes, anti-patterns and interview traps

| Mistake | Why it hurts | Fix |
|---|---|---|
| Start with components ("Kafka, Redis, Cassandra...") | Technology selected before the problem is measured | Requirements and estimation first; justify each box with a requirement |
| Skipping estimation or doing it as ritual | Numbers drive choices; a 50 rps system is a single Postgres | Estimate, then say what the number implies ("this fits on one primary; sharding is premature") |
| Premature distribution | Microservices, sharding and multi-region before one node is saturated | Prove the single-node limit; design the migration path instead |
| Resume-driven design | Exotic components with no requirement for them | "What requirement does this satisfy and what is the boring alternative?" |
| The happy-path-only design | Failure handling appended at the end | Draw the failure path for each critical flow while designing it |
| "Exactly-once" as a feature of the broker | It is an effect assembled from at-least-once delivery plus idempotence | Name the idempotency key and where it is checked |
| Cache as a fix for a bad data model | Hides the problem, adds invalidation bugs | Fix the query/index first; cache what remains with an explicit staleness bound |
| Ignoring skew | Averages hide hot keys, hot partitions and celebrity users | Ask the key distribution; compute max/mean load |
| Retry everywhere | Multiplicative amplification and metastable failures | One retry layer, budgets, jitter, idempotency |
| Unbounded queues and pools | Latency grows without limit; memory exhaustion | Bound everything; decide what to drop |
| Treating the database as stateless | Failover, replica lag and migrations are the hard parts | Describe write path, durability, failover and schema change explicitly |
| Averages as SLOs | Hide tails | Percentiles from histograms, measured open-loop |
| Naming CAP and stopping | CAP is a statement about partitions only | Discuss the behavior during a partition and the latency cost without one (PACELC) |
| Not saying what you will not build | Unbounded scope; reviewer fills in a harder system | Explicit non-goals |
| Monologue | Misses what the interviewer wants to probe | Pause at phase boundaries; ask whether to go deeper |
| Capstone-specific: testing at 5% of target load and claiming the target | Nonlinear effects appear near saturation | Plot the latency-versus-load curve through the knee; mark the point where p99 doubles |
| Capstone-specific: closed-loop load tests | Coordinated omission hides queueing | Use open-loop `sdm load http` and report from intended send times |
| Capstone-specific: a failure injection with no hypothesis | Nothing to falsify; no learning | Write the prediction before running |

## 16. Final self-assessment matrix

Rate each row 0-3: 0 cannot do, 1 can explain, 2 can do with references, 3 can do from memory and teach. Evidence is an artifact you produced, not a feeling. Target: no row below 2 and at least 70% at 3 before calling yourself done. Revisit any row under 2 using the named module's `review.md` and `drills.md`.

| Module | Demonstrable skill | Evidence artifact |
|---|---|---|
| 00 Method and estimation | Estimate rps, storage, bandwidth and nodes in 10 minutes within 3x; write a design doc skeleton | Calculator runs and the estimation sections of all four capstones |
| 01 Networking and web | Account for DNS, TCP, TLS and HTTP version costs in a request; place a CDN or proxy | Measured connection setup table; scenarios 7 and 8 results |
| 02 Performance and queueing | Predict latency vs utilization; run open-loop tests; explain coordinated omission | Load-vs-latency curve with the knee marked, theory from `sdm sim queue` beside it |
| 03 Data modeling | Draw ERDs with cardinalities from requirements; justify a denormalization with numbers | The marketplace ERD and the order/stock model ADR |
| 04 Databases deep dive | Read query plans; choose indexes; explain MVCC and isolation anomalies; B-tree vs LSM | Plan annotations for the 5 slowest queries of capstone 1; the stock-update isolation analysis |
| 05 Scaling databases and consistency | Pick replication and sharding with numbers; handle lag and failover | Shard-key ADR; scenario 4 and the AT-M5 durability result |
| 06 Caching | Size a cache from a trace; choose invalidation; prevent stampedes | Hit-ratio curve; scenario 5 results |
| 07 Load balancing and traffic mgmt | Configure L4/L7 balancing and health checks; rate limit and shed load | Flash-sale admission design and measurements; scenario 1 |
| 08 Messaging and event-driven | Choose queue vs log; implement idempotency, outbox, saga | Capstone 3 reconciliation; capstone 1 outbox |
| 09 Distributed systems theory | Reason about ordering, quorums, consensus, CAP/PACELC | Written leader-failure walkthrough (question 5) and partition behavior in scenario 2 |
| 10 Reliability and failure handling | Place timeouts, retries, breakers, bulkheads; run game days; write postmortems | The gauntlet report and a postmortem for the worst scenario |
| 11 Architecture styles and API design | Choose monolith vs services; design versioned, evolvable APIs | API spec with versioning rules; the section 6.5 schema evolution |
| 12 Observability and operations | Define SLIs and SLOs; burn-rate alerts; traces; runbooks | Dashboards, alert rules and three runbooks per capstone |
| 13 Security and multi-tenancy | Threat model; authN/Z; tenant isolation; PII lifecycle | STRIDE table for capstone 1; answers to questions 22-24 |
| 14 Storage, search and data processing | Choose search, object, OLAP stores; stream vs batch; windows and watermarks | Capstone 3 and the search-vs-SQL measurement in capstone 1 |
| 15a/15b Case studies | Produce a complete design for new prompts in 45 minutes | Scores on 20 timed prompts, trend over the plan |
| 16 Capstones and design practice | Run a review, present trade-offs, write ADR/RFC | Review notes of your own design; five ADRs per capstone |

## 17. Twelve-week plan: from this curriculum to staff-level fluency

Assumes 8-10 hours per week alongside the capstones. The learning signal is **feedback**: schedule peer or self reviews, not just building.

| Week | Focus | Deliverable | Checkpoint |
|---|---|---|---|
| 1 | Gap analysis: fill the self-assessment matrix; redo the 5 lowest drills; calibrate estimation with 5 timed estimates | Matrix with evidence and a gap list | Every row has an honest score |
| 2 | Capstone 1 spec, estimation, ERD, ADRs; generate data (L1 volume) | `spec.md`, design doc up to Architecture | Predictions written for baseline and flash sale |
| 3 | Capstone 1 build and baseline load; fix the bottleneck | AT-M1 to AT-M4 passing; `RESULTS.md` | p99 at 50%, 80%, 100% of target rps plotted |
| 4 | Capstone 1 flash sale, failures, review (section 9) | Complete design doc; review notes | Score of 80+ against the shared rubric |
| 5 | Capstone 2 spec and estimate; gateway and message path | `spec.md`; connection scaling at 4 scales | Per-connection memory and CPU curves |
| 6 | Capstone 2 presence, reconnect storm, extrapolation | AT-C1 to AT-C5 | Extrapolation table with uncertainty |
| 7 | Capstone 3 pipeline and exactly-once design | Pipeline running at 20k eps; ledger design ADR | AT-A1 and AT-A6 pass |
| 8 | Capstone 3 outage, replay, poison, late data; reconciliation | AT-A2 to AT-A5 | Reconciliation difference zero in all scenarios |
| 9 | Capstone 4: write ten hypotheses, build the runner, scenarios 1-5 | Hypotheses committed; first-run results | At least three misses found |
| 10 | Capstone 4: scenarios 6-10, fixes, re-run failed ones | Gauntlet report, postmortem, runbooks | Pass at 70+ on second run |
| 11 | Write an RFC for a cross-cutting change to a capstone (for example multi-region); review a peer's or your own old design | RFC, review notes | RFC lists two serious alternatives |
| 12 | Mock interviews (5 prompts, 3 with another person); retrospective; next-12-month plan | Scores; updated matrix | Weighted score 70+ on three consecutive prompts |

Running thread across all weeks: **two timed prompts per week** (section 11), a **weekly design review** of one earlier artifact, and a **one-page decision log** (what you chose, what it cost, what you would revisit). Staff-level fluency includes writing: if you cannot explain a decision in a half-page, you do not yet own it.

What staff-level adds beyond this plan, and how to practice it: read postmortems from other organizations and predict the contributing factors before reading the analysis; review other people's designs weekly; practice saying "no" with a reason and an alternative; estimate cost (not only capacity) in every design; and track how often your predictions were correct, since calibration is the skill.

## 18. Day-by-day plan (1.5-3 h per day)

The capstones themselves run as the multi-week blocks in section 17. These nine guided days set up the toolchain and the practice habits, and they point to the companion files.

| Day | Do | Files |
|---|---|---|
| 1 | Read sections 1-3 and 8. Set up the capstone repo layout, the scenario runner, and the calculator with your own node measurements. Redraw the section 2 loop from memory | `labs.md` (calculator and runner labs) |
| 2 | Capstone 1: read section 4, write `spec.md` and the estimation; generate L1 data; predict baseline latency | `project.md` (marketplace), `labs.md` |
| 3 | Read sections 5 and 6; write the capstone-2 extrapolation plan and the capstone-3 exactly-once ADR on paper before building anything | `project.md` |
| 4 | Read section 7; write the ten-scenario hypotheses for a system you already built (a module project or capstone 1) and run scenarios 1, 2 and 5 | `labs.md` (failure schedule lab) |
| 5 | Read sections 9 and 10; run a full design review of a past project design doc with `templates/review-checklist.md`; answer 10 of the 30 questions aloud | `review.md` |
| 6 | Read sections 11 and 12; do one 45-minute solo prompt, record it, grade it | `drills.md` (timed prompts) |
| 7 | Read sections 13-15; rewrite one earlier design's trade-off paragraph in the five-part form; write one ADR and the first half of an RFC | `drills.md` |
| 8 | Complete the self-assessment matrix (section 16) with evidence; list the six lowest rows and their remediation drills | `review.md` |
| 9 | Pair mock interview (or second solo); set up the 12-week calendar; commit predictions for week 2 | `review.md`, `project.md` |

Weekly review (as in the roadmap): update `PROGRESS.md`, redo the two weakest drills, write the "learned X, wrong about Y, do not yet understand Z" paragraph.

## 19. Further reading

Books:

* Martin Kleppmann, *Designing Data-Intensive Applications* (2017): the primary reference behind most of this curriculum; chapters on replication, partitioning, transactions, consistency, stream processing.
* Betsy Beyer et al., *Site Reliability Engineering* (Google, 2016) and *The Site Reliability Workbook* (2018): SLOs, error budgets, burn-rate alerting, postmortems, incident response.
* Michael Nygard, *Release It!* (2nd ed., 2018): stability patterns and anti-patterns, the source of most failure-mode vocabulary.
* Alex Petrov, *Database Internals* (2019).
* Theo Schlossnagle, *Scalable Internet Architectures*; John Allspaw, *The Art of Capacity Planning*.
* Casey Rosenthal and Nora Jones, *Chaos Engineering* (2020).
* Tyler Akidau et al., *Streaming Systems* (2018).
* Will Larson, *Staff Engineer* (2021); Tanya Reilly, *The Staff Engineer's Path* (2022): the non-technical half of staff-level work, including writing and influence.
* Alex Xu, *System Design Interview* (2020): a catalog of interview-style designs to compare against your own.

Papers and essays:

* Dean and Barroso, "The Tail at Scale" (2013).
* DeCandia et al., "Dynamo: Amazon's Highly Available Key-value Store" (2007).
* Corbett et al., "Spanner: Google's Globally-Distributed Database" (2012).
* Pat Helland, "Life beyond Distributed Transactions: an Apostate's Opinion" (2007; revisited in 2016).
* Bronson et al., "Metastable Failures in Distributed Systems" (HotOS 2021).
* Richard Cook, "How Complex Systems Fail" (short essay; read before running any game day).
* Akidau et al., "The Dataflow Model" (VLDB 2015).
* Marc Brooker, "Timeouts, retries, and backoff with jitter" (Amazon Builders' Library).
* Michael Nygard, "Documenting Architecture Decisions" (2011).
* Kafka KIP-98, "Exactly Once Delivery and Transactional Messaging", for the idempotent-producer and transaction mechanisms referenced in capstone 3.

Public postmortems worth studying as design-review practice are listed in module 10; apply the section 9 checklist to each.
