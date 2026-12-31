# Roadmap: 30 weeks, 1.5-3 hours per day

The plan assumes 5 study days per week (1.5-3 h each), 1 weekly review day (1.5-2 h) and 1 rest day. Total
study effort is about 146 study days (roughly 290-440 hours) plus 30 review days. Module day counts come from the
module table in [README.md](README.md). Module numbers are a valid topological order of the dependency graph.

If you fall behind, drop stretch goals and Docker-heavy optional labs first, never the design documents or the
"break it" steps. If you are ahead, do the stretch goals in each `project.md`.

## Weekly rhythm

| Day | Activity |
|---|---|
| Study day 1-2 | Lesson reading in chunks; redraw diagrams from memory |
| Study day 3-4 | Labs (predict, run, compare, break) |
| Study day 5 | Drills or project milestone |
| Review day (day 6) | Weekly review: see checklist below |
| Rest day (day 7) | Off. Seriously: retention needs sleep |

Modules do not fit weeks exactly; the table below tells you which module days fall in which week. Where a module
has a project, plan 40-50% of its days for it (a project is multi-session by design).

### Weekly review checklist (about 1.5-2 hours)

1. Update `PROGRESS.md`: tick labs, set project status, record drill scores.
2. Re-do the two drills you scored lowest on, without notes.
3. Write one paragraph: "This week I learned X; I was wrong about Y; I do not yet understand Z."
4. Add every term you hesitated on to your personal list; check against `GLOSSARY.md`.
5. Redraw from memory the one diagram of the week that matters most.
6. Re-read your incident journal entries from this week; write or update a postmortem for the most instructive one.
7. Plan next week: list the specific labs and the milestone you will finish.

## Week-by-week plan

"Day ranges" refer to the module's day-by-day plan in its README.

| Week | Module days | Focus | Checkpoint (end of week) |
|---|---|---|---|
| 1 | 00 d1-5 | Method, requirements, estimation, first design doc | Produce estimation for 3 systems in under 15 minutes each, within 3x of reference answers. Design doc for module 00 project drafted |
| 2 | 01 d1-5 | DNS, TCP, TLS, HTTP versions | Measure connection setup cost (DNS, TCP, TLS) against a local and a delayed (`sdm proxy`) endpoint; explain results |
| 3 | 01 d6-7; 02 d1-3 | Proxies and CDNs; queueing basics, Little's law | Module 01 project design doc done. Verified Little's law with `sdm sim queue` and a real backend |
| 4 | 02 d4-7; 03 d1 | Utilization and tail latency, open- vs closed-loop testing; start data modeling | Module 02 project done. Can explain coordinated omission with your own data. Review: **Checkpoint A** (see below) |
| 5 | 03 d2-6 | Entities, relationships, keys, normalization, ERDs | Three ERDs drawn from requirements with cardinalities, keys and justified denormalizations |
| 6 | 03 d7-9; 04 d1-2 | Data modeling project; storage engine fundamentals | Module 03 design doc with ERD trade-off analysis complete. Postgres loaded with 1M users |
| 7 | 04 d3-7 | B-trees vs LSM, indexes, query plans | Measured index vs seq scan on 1M-10M rows; explained every plan node in 5 queries |
| 8 | 04 d8-10; 05 d1-2 | Transactions, MVCC, isolation anomalies; replication basics | Reproduced at least 3 isolation anomalies; module 04 project done. **Checkpoint B** |
| 9 | 05 d3-7 | Replication lag, failover, read scaling | Demonstrated stale read and measured lag under write load; performed a failover and verified data with `sdm util checksum` |
| 10 | 05 d8-10; 06 d1-2 | Sharding, NoSQL families; cache patterns | Sharding scheme chosen and justified with `sdm sim shard` results; module 05 project done |
| 11 | 06 d3-7 | Cache sizing, eviction, stampedes, invalidation | Hit-ratio curve for a Zipf trace; stampede reproduced and mitigated; module 06 project done |
| 12 | 07 d1-5 | L4/L7 balancing, algorithms, health checks | HAProxy and nginx balancing 4 backends; measured effect of algorithm under skewed latency |
| 13 | 07 d6-7; 08 d1-3 | Rate limiting, traffic shaping; queues vs logs | Module 07 project done. Produced/consumed with Redpanda; measured throughput vs batch size |
| 14 | 08 d4-8 | Delivery semantics, idempotency, outbox, sagas | Demonstrated duplicate delivery and fixed with idempotency keys. **Checkpoint C** |
| 15 | 08 d9; 09 d1-4 | Event-driven project; time, clocks, ordering | Module 08 project done. Explained happens-before with a worked example |
| 16 | 09 d5-9 | Consensus, quorums, CAP/PACELC, coordination | Ran `sdm sim raft` with partitions; explained every election; module 09 project done |
| 17 | 10 d1-5 | Timeouts, retries, backoff, breakers, bulkheads | Retry storm reproduced and fixed with budgets and jitter |
| 18 | 10 d6-8; 11 d1-2 | Degradation, game days; monolith vs services | Module 10 project done, including a game day report. Started architecture comparison |
| 19 | 11 d3-7 | Service boundaries, API design, evolution, versioning | Module 11 project done. API review checklist applied to two APIs |
| 20 | 12 d1-5 | Metrics, logs, traces, dashboards, SLOs | Prometheus and Grafana dashboard for a backend; alert on burn rate. **Checkpoint D** |
| 21 | 12 d6-7; 13 d1-3 | Runbooks, incident response; threat modeling, authN/Z | Module 12 project done. Threat model (STRIDE) of one earlier project |
| 22 | 13 d4-6; 14 d1-2 | Tenant isolation, privacy; object storage, search | Module 13 project done. Object-store lab running |
| 23 | 14 d3-7 | Search indexing, stream and batch processing | Compared batch and streaming pipelines on the same 10M-event dataset |
| 24 | 14 d8; 15a d1-4 | Module 14 project; first case studies | Module 14 project done. Two case studies fully designed and load-tested |
| 25 | 15a d5-9 | Case studies: feed, chat, payments, etc. | At least four case studies with design docs |
| 26 | 15a d10; 15b d1-4 | Finish case studies I; begin advanced designs | 15a done. Failure analysis written for each case study. **Checkpoint E** |
| 27 | 15b d5-8; 16 d1 | Finish advanced case studies; start capstone | 15b done. Capstone selected and requirements signed off |
| 28 | 16 d2-6 | Capstone build and load test | Capstone running at target load profile with metrics |
| 29 | 16 d7-11 | Capstone failure testing, design review, timed interviews | Capstone game day done; reviewed a peer's (or your own old) design with `templates/review-checklist.md`; three timed 45-minute interviews |
| 30 | 16 d12; final review | Final design doc, retrospective | Capstone design doc complete. Full retro; gap list; next steps plan |

## Module-to-week mapping (summary)

| Module | Weeks | Study days |
|---|---|---|
| 00 Method and estimation | 1 | 5 |
| 01 Networking and web fundamentals | 2-3 | 7 |
| 02 Performance, queueing and load testing | 3-4 | 7 |
| 03 Data modeling and database design | 4-6 | 9 |
| 04 Databases deep dive | 6-8 | 10 |
| 05 Scaling databases and consistency | 8-10 | 10 |
| 06 Caching | 10-11 | 7 |
| 07 Load balancing and traffic management | 12-13 | 7 |
| 08 Async processing and messaging | 13-15 | 9 |
| 09 Distributed systems theory | 15-16 | 9 |
| 10 Reliability and failure handling | 17-18 | 8 |
| 11 Architecture styles and API design | 18-19 | 7 |
| 12 Observability and operations | 20-21 | 7 |
| 13 Security and multi-tenancy | 21-22 | 6 |
| 14 Storage, search and data processing | 22-24 | 8 |
| 15a Case studies I | 24-26 | 10 |
| 15b Case studies II | 26-27 | 8 |
| 16 Capstones and design practice | 27-30 | 12 |

## Checkpoints

Checkpoints are honest self-assessments. If you cannot meet one, spend the next week's review day and a
buffer day on the gap before continuing.

### Checkpoint A (end of week 4): estimation and performance literacy

* Estimate QPS, storage, bandwidth and server count for a new system in 10 minutes, stating assumptions.
* Explain why latency rises nonlinearly with utilization and show it with a measurement.
* Run a correct open-loop load test and explain why a closed-loop test would have misled you.
* Recite the cheatsheet latency table within an order of magnitude.

### Checkpoint B (end of week 8): data foundations

* Draw an ERD for a new domain with correct cardinalities and justify one denormalization with numbers.
* Read an `EXPLAIN (ANALYZE, BUFFERS)` plan and say what to change and why.
* Name the anomalies each isolation level permits and reproduce two.
* Explain B-tree vs LSM write and read amplification trade-offs.

### Checkpoint C (end of week 14): scaling building blocks

* Choose and justify replication and sharding schemes for a given workload; quantify rebalancing cost.
* Size a cache from a trace, and describe three invalidation strategies and their failure modes.
* Configure an L7 load balancer with health checks; show what a slow backend does to each algorithm.
* Explain at-most-once, at-least-once and effectively-once delivery with a concrete mechanism for each.

### Checkpoint D (end of week 20): reliability and operations

* Given a dependency graph, identify which failures cascade, and add the three controls that stop them.
* Define SLIs and SLOs for a service and derive an error budget policy.
* Explain Raft leader election, commit, and what a partition does, using simulator output.
* Produce a dashboard that answers "is it broken, and where" in under two minutes.

### Checkpoint E (end of week 26): end-to-end design

* Produce a complete design document for an unseen system in 3 hours, covering every template section.
* Run it through a failure analysis: three failures, blast radius, detection, mitigation.
* Show a capacity plan with headroom and a growth projection to 10x.

## Buffer and adaptation

* Weeks 4, 8, 14, 20, 26 contain checkpoints; each has an implicit 1-day slip allowance by shifting the
  following review day. If you slip more than 2 days in total, absorb it by cutting stretch goals, not labs.
* Week 30 has only one module study day; use the rest for the retrospective and gap closing.
* If you work full-time and can only manage 1-1.5 h/day, stretch the plan to about 50 weeks: keep
  the same sequence and halve the daily scope.
* Fast track (12-14 weeks): do the lessons, the "break it" steps, drills, and one project in every
  second module (03, 05, 08, 10 are the highest value), then capstones.

## Interview-readiness milestones

| After week | You can credibly do |
|---|---|
| 4 | Estimation round; explain latency vs load |
| 10 | Design a read-heavy data system with storage, caching and scaling story |
| 16 | Discuss consistency, consensus and replication trade-offs at depth |
| 20 | Discuss reliability, SLOs and incident handling with real experience to cite |
| 26 | Full 45-60 minute design interviews on core product systems |
| 30 | Staff-level design reviews and open-ended architecture discussions |
