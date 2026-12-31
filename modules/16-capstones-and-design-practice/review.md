# Module 16 review: design-review catalog, mock-interview protocol and 12-week plan

This file is used three ways: as the question bank when you review a design (yours or a peer's), as the script for mock interviews, and as the calendar for the last twelve weeks. Answer questions aloud first, then open the
model answer. A strong answer always contains a number or a mechanism; a weak one contains an adjective.

## Part A: Design-review question catalog (30 questions with model answers)

Ten lenses, three questions each (matching the ten-point checklist in `project.md` section 6). Each model answer says what the author should say; the **Weak signal** line says what to challenge.

### 1. Requirements traceability

**Q1. Which requirement is hardest to satisfy, and what did you do about it?**
<details><summary>Model answer</summary>
Names the dominant requirement with its number (for example zero oversell at 2,000 rps on one row), points to the mechanism (database predicate, gate, queue), and states what it costs elsewhere (queueing delay for admitted buyers, a more complex failure path).
<br>Weak signal: "they are all equally important".
</details>

**Q2. What did you decide not to support?**
<details><summary>Model answer</summary>
Explicit non-goals with reasons: for example no cross-region writes in v1 because it forces conflict resolution that a 99.9% SLO does not need; no per-message encryption search; no exactly-once delivery to third parties (effects only).
<br>Weak signal: an empty non-goals section.
</details>

**Q3. What changes at 10x traffic or 100x data?**
<details><summary>Model answer</summary>
The first component to break, its limit, and the change with a migration path: for example the single Postgres primary at about 10-30k simple writes/s, then shard by tenant or user with logical shards, a directory, and a verified backfill.
<br>Weak signal: "scale horizontally".
</details>

### 2. Single points of failure

**Q4. What is your single point of failure?**
<details><summary>Model answer</summary>
Lists them: single-region primary (accepted, RTO from restore 30 minutes), the deploy pipeline, DNS, the certificate authority and the secrets store, a single leader; each with probability, impact and the mitigation or accepted risk.
<br>Weak signal: "there is none".
</details>

**Q5. The leader dies; walk me through it.**
<details><summary>Model answer</summary>
Detection time (heartbeat interval x missed beats, e.g. 1 s x 3), election or promotion, what clients see (errors or retries for N seconds), how in-flight writes resolve (acked ones are on a quorum or synchronous replica), and the fencing token or term that prevents the old leader from acting after it returns.
<br>Weak signal: relies on a timeout to be "long enough".
</details>

**Q6. What does the data plane need from the control plane at runtime?**
<details><summary>Model answer</summary>
Ideally nothing on the request path: cached config and last-known-good routing keep serving when the control plane is down; state which components fail closed (authorization) and which fail open (feature flags default to safe values).
<br>Weak signal: every request calls the config service.
</details>

### 3. Data-loss windows

**Q7. When you return success, what has been persisted and where?**
<details><summary>Model answer</summary>
Precisely: written to the WAL and fsynced on the primary, acknowledged by one synchronous replica, or neither. With asynchronous replication, the loss window on primary loss equals the replication lag at that instant (measured in seconds, with the alert threshold).
<br>Weak signal: "it is durable".
</details>

**Q8. How do you know your backups work?**
<details><summary>Model answer</summary>
A scheduled restore into a scratch environment with checksum comparison and a measured restore time; RTO is that measured number. Point-in-time recovery tested too. An untested backup is an absent backup.
<br>Weak signal: "we back up nightly".
</details>

**Q9. A bug wrote bad data for three hours. How do you recover?**
<details><summary>Model answer</summary>
Point-in-time recovery to before the bug or replay from an immutable event log with the corrected logic; reconcile; then fix downstream copies (search, caches, OLAP) which replication has already infected. Replication is not a backup against corruption.
<br>Weak signal: "fail over to the replica".
</details>

### 4. Consistency

**Q10. Which operations need strong consistency?**
<details><summary>Model answer</summary>
A table per operation: strong only for the narrow invariant (stock, balance, uniqueness, idempotency key), session or read-your-writes for the user's own data, eventual with a stated staleness bound elsewhere (search 30-60 s, caches 60 s).
<br>Weak signal: everything strongly consistent or everything eventual.
</details>

**Q11. A user writes and immediately reads from a replica.**
<details><summary>Model answer</summary>
Can be stale. Fixes: route that user to the primary for a window after a write, carry the commit position in a session token and read from a replica that has caught up, or use lag-aware routing. The cost is extra primary load; measure the stale-read rate.
<br>Weak signal: "replicas are in sync".
</details>

**Q12. Two regions accept writes for the same entity.**
<details><summary>Model answer</summary>
Partition ownership (a home region per entity with epoch fencing), or merge by data type (add-wins sets, counters, escrowed quotas), or LWW with hybrid logical clocks for data that tolerates loss. State the data-loss consequence of the choice.
<br>Weak signal: LWW by wall-clock for orders.
</details>

### 5. Failure domains

**Q13. What happens when a dependency is slow, not down?**
<details><summary>Model answer</summary>
Timeouts below the caller's deadline, deadline propagation, bulkheads, circuit breaking and concurrency limits, with the arithmetic: concurrency = rate x latency, so a 10x latency increase needs 10x slots or sheds load; show pool sizes.
<br>Weak signal: only discusses crashes.
</details>

**Q14. How do retries behave across layers?**
<details><summary>Model answer</summary>
Three layers retrying 3 times amplify up to 27x. Retry at one layer, with a budget (for example 10% extra requests), exponential backoff with jitter, and idempotent operations; propagate "do not retry" on overload (429/503 with Retry-After).
<br>Weak signal: "clients retry with backoff" with no budget.
</details>

**Q15. Blast radius of one bad deploy or one noisy tenant?**
<details><summary>Model answer</summary>
Cells or partitions, canaries at 1-5% with automatic rollback on SLO burn, per-tenant quotas and shuffle sharding. State the worst-case percentage of users affected (for example canary 5% for 2 minutes).
<br>Weak signal: "we test in staging".
</details>

### 6. Capacity

**Q16. Where does the system saturate first?**
<details><summary>Model answer</summary>
Component, resource (CPU, I/O, connections, lock), the rps from measurement, and the metric that shows you are at 70% of it (for example DB pool wait time). Shows the load-latency curve with the knee.
<br>Weak signal: no measurement.
</details>

**Q17. What happens past saturation?**
<details><summary>Model answer</summary>
Graceful: bounded queues, rejection with 429/503 and Retry-After, priority shedding (keep checkout, drop recommendations). Ungraceful: unbounded queues, latency grows without limit, goodput falls (metastable failure). Show which one you built and test it at 1.5x and 10x.
<br>Weak signal: "autoscaling will handle it".
</details>

**Q18. How did you size the cache, and what if it is cold?**
<details><summary>Model answer</summary>
From a hit-ratio curve on the real key distribution (for example 5% of keys gives 90%), the database load at 0% hit ratio computed and compared with its ceiling, and cold-start mitigations: single-flight, jittered TTL, warm-up, admission control.
<br>Weak signal: "we cache the hot data".
</details>

### 7. Cost

**Q19. What are the top three cost drivers?**
<details><summary>Model answer</summary>
Typically compute, cross-zone and egress traffic, and storage with replication and retention; with monthly numbers and the knob for each (tiering, compression, sampling, retention, committed use).
<br>Weak signal: cost not estimated.
</details>

**Q20. What would you cut to run at half the budget?**
<details><summary>Model answer</summary>
A ranked list of degradations with user impact: drop a replica tier, lengthen cache TTLs, sample traces, shorten retention, defer analytics freshness; shows which requirements are load-bearing.
<br>Weak signal: "we would not cut anything".
</details>

**Q21. How does cost scale with traffic versus data?**
<details><summary>Model answer</summary>
Separates costs that scale with requests (app nodes, egress), with stored data (disks, replicas, backups) and with retained history; identifies which dominates at 10x and the architectural lever (CDN offload, compaction, cold tiers).
<br>Weak signal: single combined number.
</details>

### 8. Security

**Q22. What are the trust boundaries and what crosses them?**
<details><summary>Model answer</summary>
Boundaries drawn on the diagram; each crossing has authentication, authorization, validation and rate limiting; internal services do not trust the network (mutual TLS or signed tokens); secrets are not in images.
<br>Weak signal: "internal traffic is trusted".
</details>

**Q23. How are tenants isolated?**
<details><summary>Model answer</summary>
Shared schema with tenant id and row-level policy, schema per tenant, or database per tenant, with the isolation-versus-operations trade-off; noisy-neighbor controls (quotas, bulkheads); tests that a tenant cannot read another's rows.
<br>Weak signal: application code filters by tenant only.
</details>

**Q24. Where is PII, and how is it deleted?**
<details><summary>Model answer</summary>
An inventory of copies (primary, replicas, backups, logs, search, OLAP, caches); a deletion path reaching all of them, or crypto-shredding with per-user keys; backup retention clock stated.
<br>Weak signal: deletes from the primary only.
</details>

### 9. Operability

**Q25. How will you know it is broken before users tell you?**
<details><summary>Model answer</summary>
SLO burn-rate alerts (for example 14.4x burn over 1 hour on a 30-day 99.9% SLO consumes 2% of the monthly budget; 6x over 6 hours as the slower tier), synthetic probes, and dashboards of saturation, errors and latency per dependency.
<br>Weak signal: CPU alerts only.
</details>

**Q26. Walk through diagnosing a slow request.**
<details><summary>Model answer</summary>
Trace id from the response header; spans per hop to find the longest; correlate logs by trace id; check saturation of that component; compare with the baseline. If this walkthrough is impossible, the design is not observable.
<br>Weak signal: "grep the logs".
</details>

**Q27. How is it deployed and rolled back?**
<details><summary>Model answer</summary>
Progressive delivery with automatic rollback on SLO burn; schema changes via expand, migrate, contract so code and schema roll back independently; feature flags with a kill switch.
<br>Weak signal: rollback means restore a backup.
</details>

### 10. Migration

**Q28. How do you migrate the data with no downtime?**
<details><summary>Model answer</summary>
CDC or dual-write into the new store, a consistent snapshot backfill (record the LSN, stream from it), continuous verification (counts, checksums, shadow reads), cutover by percentage, keep the old path until verified, plan the rollback; time the backfill with arithmetic.
<br>Weak signal: "a maintenance window".
</details>

**Q29. How do you change the shard key later?**
<details><summary>Model answer</summary>
You mostly do not; it is a migration project. Reduce risk by choosing a high-cardinality, evenly distributed key, an indirection layer (directory), and many more logical shards than nodes (for example 1,024 on 8 nodes) so rebalancing moves whole shards.
<br>Weak signal: assumes online resharding is a flag.
</details>

**Q30. What is the next migration this design makes hard?**
<details><summary>Model answer</summary>
Names a lock-in honestly: a proprietary API, a shard key embedded in clients, a schema in many consumers, and the cost of leaving it; says what you did to limit it.
<br>Weak signal: "none".
</details>

---

## Part B: Mock-interview protocol

### B.1 Session structure (45 minutes)

| Minutes | Phase | What the candidate produces |
|---|---|---|
| 0-5 | Requirements and scope | functional list, non-functional targets, non-goals, clarifying questions |
| 5-10 | Estimation | assumptions and arithmetic for rps, storage, bandwidth, node counts; the bottleneck resource |
| 10-15 | API and data model | endpoints, entities, keys, indexes |
| 15-30 | Architecture | diagram; two critical flows; components justified by requirements |
| 30-40 | Deep dive | the hardest part: hot spot, consistency, one component's failure, a scaling step |
| 40-45 | Wrap-up | trade-offs, monitoring, what to build next |

With 60 minutes extend the deep dive to 20 minutes and add a second failure scenario.

### B.2 Solo mode

1. Roll a die twice (or pick from `drills.md`) to choose a prompt. Set a 45-minute timer. Record audio or write on one sheet. Look nothing up.
2. Grade within an hour (15 minutes) using the weighted rubric in `drills.md`; list three things done well and three missed with quotes.
3. Spend 30 minutes producing the reference design with notes allowed; diff against the session; write one sentence per difference.
4. Typical finding: estimation was skipped or the failure handling came in the final two minutes.

### B.3 Pair mode (candidate and interviewer)

The interviewer holds the prompt, the "must hit" list and six follow-ups. Rules:

1. Answer clarifying questions with usable numbers; say "your call" when the candidate should decide and note whether they do.
2. Do not help early. At minute 30 push the weakest area with exactly one of: "what if this node dies", "10x the load", "this must be strongly consistent", "cost is capped at half".
3. Take notes against the rubric in real time; record quotes.
4. Give feedback immediately: scores first, then the one change that would add the most points.

Group of three adds an observer who only times phase boundaries and counts interruptions. Rotate roles every round.

### B.4 Scoring sheet

Copy per session: prompt, date, duration; scores 0-4 for Requirements (10), Estimation (15), Data model (15), Architecture (20), Trade-offs (15), Failure handling (15), Communication (10); weighted score `sum(score x weight)/4`; three strengths; three misses; the one change; the repeat date if under 60.

### B.5 Calibration and anchors

* 0 absent; 1 named but generic ("use a cache"); 2 correct but unquantified or one option considered; 3 quantified, justified, alternative rejected with a reason; 4 staff: names the dominating constraint, shows the number, states what would change the decision, and anticipates the follow-up.
* Weighted bands: below 50 not ready; 50-69 senior-capable with gaps; 70-84 strong; 85+ staff-level performance.
* Calibrate by scoring the same recorded session twice a week apart; scores should agree within 5 points.

### B.6 Cadence and exit criteria

Two prompts per week for ten weeks (20 in total); repeat any prompt under 60 after one week; at least three of the 20 with someone other than yourself; done when three consecutive prompts score 70 or higher, at least one with an external interviewer.

### B.7 Self-check on the habits

Answer yes or no after each session: Did I state requirements and non-goals before drawing? Did I do arithmetic with units and conclude something from it? Did I name the single hardest problem? Did I draw the failure path of one critical flow? Did I state what would flip a decision? Did I pause at phase boundaries? Three "no" answers mean repeat the prompt.

---

## Part C: Twelve-week plan

Assumes 8-10 hours per week alongside the capstones. Every week ends with a checkpoint; if you miss it, repeat the week's key activity before moving on rather than skipping ahead. Running threads in every week: two timed prompts (Part B), one weekly design review of an earlier artifact using Part A, and a one-page decision log (what you chose, what it cost, what you would revisit).

| Week | Focus | Deliverable | Checkpoint (exit criterion) |
|---|---|---|---|
| 1 | Gap analysis | Self-assessment matrix (README 16) with evidence; five lowest drills redone; five timed estimates | Every row has an honest score; estimates within 3x of reference |
| 2 | Capstone 1 spec and estimate; lab 1 and lab 2 (calculator, runner) | `spec.md`, design doc through Architecture, `predictions.md` committed | Predictions numeric and committed |
| 3 | Capstone 1 build and baseline; lab 3 (knee curve) | AT-M1 to AT-M4 pass; first `RESULTS.md` | p99 at 50%, 80%, 100% of target plotted; knee marked |
| 4 | Capstone 1 flash sale, failures, self-review; lab 4 | Complete design doc; review notes from Part A | Score 80 or higher on the shared rubric |
| 5 | Capstone 2 spec and gateway; lab 5 | `spec.md`; four-scale connection measurements | Per-connection memory and CPU fitted |
| 6 | Capstone 2 presence, storms, extrapolation; lab 6 | AT-C1 to AT-C5 | Extrapolation table with uncertainty and binding limit |
| 7 | Capstone 3 pipeline, exactly-once ADR; lab 7 | Pipeline at 20k eps; ledger ADR | AT-A1 and AT-A6 pass |
| 8 | Capstone 3 outage, replay, poison, late data | AT-A2 to AT-A5 | Reconciliation difference 0 in every scenario |
| 9 | Capstone 4: hypotheses, runner, scenarios 1-5; lab 8 | Committed hypotheses; first-run results | At least three misses found and logged |
| 10 | Capstone 4: scenarios 6-10, fixes, reruns; labs 9 and 10 | Gauntlet report, postmortem, three runbooks | Second run scores 70 or higher |
| 11 | RFC for a cross-cutting change (for example multi-region); review a peer's or your own old design | RFC with two serious alternatives; review notes | RFC reviewed against the ten-point checklist with no unanswered row |
| 12 | Mock interviews (five prompts, three with another person); retrospective and next-twelve-months plan | Scores; updated matrix | Weighted score 70 or higher on three consecutive prompts |

### Weekly ritual (30 minutes, same day each week)

1. Update `PROGRESS.md` with deliverables and scores.
2. Redo the two weakest drills from earlier modules.
3. Write "learned X, was wrong about Y, do not yet understand Z" (three sentences).
4. Re-read one earlier design document cold and write three questions from Part A that it cannot yet answer.

### Staff-level additions (practice in parallel)

* Read one public postmortem per week and predict its contributing factors before reading the analysis.
* Review someone else's design weekly; practice labeling comments blocking versus non-blocking.
* Practice saying "no" with a reason and an alternative.
* Estimate cost, not only capacity, in every design.
* Track prediction accuracy: how often your predicted p99, recovery time and data-loss window were within 2x. Calibration is the skill.
* Write: if you cannot explain a decision in half a page, you do not yet own it.

### End-of-plan exit review

Run Part A against your three best artifacts and your worst; compute the self-review score (30 points each, 24 or more is review-ready); confirm the matrix has no row under 2 and at least 70% at 3; archive predictions with their outcomes. Then pick one area (storage internals, distributed consensus,
streaming, performance engineering) for the next quarter and set a measurable output (an open-source contribution, a talk, an internal RFC).
