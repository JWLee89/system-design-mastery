# Module 14 project: Analytics and search backend for an e-commerce site

Time budget: 2 working days (days 7-8 of the plan) after the labs. Language and frameworks are your choice; every requirement
is stated as observable behavior over HTTP, SQL or files. The design document is part of the deliverable and is graded.

## 1. Scenario

You are the data-platform engineer at a mid-size marketplace. The OLTP database (Postgres) holds 5 million products. The
web tier emits clickstream events at about 1,200 events per second on average (about 100M/day), with evening peaks of 3x
and flash-sale bursts of 20x for 30 seconds. Three consumers are unhappy:

1. Merchandising wants a **dashboard** (revenue proxies, views, purchases, p95 latency by country, unique visitors per hour)
   that is fresh within 60 seconds and answers in under a second. Today it runs on the OLTP primary and slows checkout.
2. Shoppers get poor **search** (`LIKE '%shoe%'`): no ranking, no typo tolerance, no typeahead.
3. Finance needs **numbers that agree**: the near-real-time dashboard and the nightly report must match within a tolerance,
   and any disagreement must be detected by the system rather than by an executive.

Build the pipeline, serving stores, and reconciliation, then document it.

## 2. Requirements

Functional (testable):

| ID | Requirement |
|---|---|
| R1 | Ingest clickstream events (schema of `sdm gen events`) from a log (Kafka-compatible topic, or a file-drop directory if you choose no broker) into an OLAP store. Duplicate delivery of the same event must not change any aggregate (define your `event_id`: a hash of the row is acceptable and must be documented). |
| R2 | Load a 5M-row product catalog (`sdm gen products`) into Postgres as the system of record. |
| R3 | `GET /dash/summary?from=&to=&country=` returns, for the window: events, purchases, unique users (approximate allowed, error stated), mean and p95 `latency_ms`, as JSON. |
| R4 | `GET /dash/timeseries?metric=&from=&to=&bucket=1m|1h` returns per-bucket values; buckets are in **event time**. |
| R5 | `GET /search?q=&category=&limit=` returns ranked products with BM25-style relevance over `title`, optional category filter, highlights not required. Typo tolerance for one-character edits on terms of 5+ characters. |
| R6 | `GET /suggest?prefix=` returns up to 8 completions in popularity order, fed from query logs you generate. |
| R7 | A product price or title change in Postgres appears in search results within 30 s via CDC or an outbox (no dual writes). |
| R8 | A streaming job produces per-minute aggregates by `(country, event_type)` with a watermark and a late-event side output; late events are counted and exposed at `GET /dash/late`. |
| R9 | A daily batch job recomputes the same aggregates for a closed day from the raw landed data, idempotently, with partition overwrite and atomic publish. |
| R10 | A reconciliation job compares stream totals with batch totals per `(day, country, event_type)`, and writes a report and a metric: pass if the relative difference is at most the stated tolerance (default 0.5%), otherwise fail with the offending keys. |
| R11 | A command `make rebuild-search` (or script) rebuilds the search index from Postgres to a new index and swaps an alias with no failed searches. |
| R12 | Raw events are also retained in object storage as Parquet or compressed CSV in `dt=YYYY-MM-DD/` partitions with files of at least 64 MB at the 100M scale (quick path: at least 16 MB). |

Non-functional targets are the SLOs in section 4.

## 3. Load profile

Dataset (seeds are fixed; record them in your design doc):

```sh
sdm gen products --count 5m --seed 140 --format ndjson --out products.ndjson            # quick path: 500k
sdm gen events   --count 100m --seed 141 --rate-per-sec 1200 --burst "at=40m,len=30s,x=20" --out events.csv   # quick path: 10m
```

At 1,200 events/s, 100M events span about 23 hours, which is the right shape for a daily batch. Replay into the topic or drop
directory at 1x (real time) for freshness tests and at maximum rate for throughput tests. Dashboard load and search load,
open loop:

```sh
# Dashboard: 20 rps constant for 5 minutes, queries drawn from a path file of realistic windows (last 1h, 6h, 24h; 8 countries)
sdm load http --url http://localhost:8090 --path-file dash_paths.txt --rps 20 --duration 5m --warmup 15s --report json --out dash.json
# Search: 150 rps with a Zipf mix of 5,000 distinct queries (generate dash-style path file with a seeded script)
sdm load http --url http://localhost:8091 --path-file search_paths.txt --rps 150 --duration 5m --warmup 15s --report json --out search.json
# Suggest: 300 rps, prefix lengths 1-4
sdm load http --url http://localhost:8091 --path-file suggest_paths.txt --rps 300 --duration 3m --report json --out suggest.json
```

Create the path files with a seeded script (any language; document the seed). Late events: disorder model from Lab 4 (99% Exp
mean 2 s, 1% uniform 0-120 s).

## 4. SLOs

| ID | SLO | Measured by |
|---|---|---|
| S1 | Dashboard endpoints p99 under 800 ms at 20 rps over the 100M-row dataset (hot and rolled-up paths); error rate under 0.1% | `sdm load http` report |
| S2 | Search p99 under 150 ms, p50 under 40 ms at 150 rps; zero-result rate on the head-query set under 2% | report; script over the query set |
| S3 | Suggest p99 under 60 ms at 300 rps | report |
| S4 | Dashboard freshness: an event produced at time `t` is visible in `/dash/timeseries` by `t + 60 s` at the 95th percentile | probe: inject marker events with unique `page` and poll |
| S5 | Search freshness: a Postgres update is visible in `/search` within 30 s at p95 | probe loop |
| S6 | Reconciliation difference at most 0.5% per `(day, country, event_type)` after late-data handling; zero difference on the idempotency test | R10 report |
| S7 | Rebuild of the search index from Postgres completes in under 30 minutes at 5M documents (quick path: 3 minutes at 500k) with zero failed searches during the alias swap | R11 script plus concurrent load |
| S8 | Ingest sustains 5,000 events/s for 10 minutes (the 3x peak with margin) with no loss, measured by row counts against input | counts |

Document hardware used. If an SLO is unattainable on your laptop, state the measured value and what you would change.

## 5. Milestones

Each has a "done when" test. Commit evidence (commands and outputs) to the appendix of your design doc.

| # | Milestone | Done when |
|---|---|---|
| M1 | Catalog and landing | R2 and R12: catalog in Postgres, raw events landed as dated partitions, file-size check script passes, row counts equal input. |
| M2 | OLAP serving | R1, R3, R4, S1, S8: events in the OLAP store (ClickHouse suggested), table design justified with granules-read numbers, rollup serving the hourly dashboard, load report meets S1. |
| M3 | Search and typeahead | R5, R6, S2, S3: Elasticsearch (or equivalent) index with analyzer choice justified by a measured zero-result rate, typeahead from generated query logs, load reports meet S2 and S3. |
| M4 | Sync | R7, S5, R11, S7: CDC or outbox keeps search fresh; rebuild script with alias swap; freshness probe. |
| M5 | Stream and batch | R8, R9, R10, S4, S6: windowed stream with watermark and late counter; idempotent daily batch; reconciliation report that passes at the tolerance and demonstrably fails when you inject a bug. |
| M6 | Failure drills and document | Section 7 drills executed and logged; design document complete per section 8. |

## 6. Acceptance tests

Run in this order; each prints PASS or FAIL.

1. **Replay idempotency.** Replay the first 1M events twice into the pipeline; aggregates for that range are identical (checksum
   per `(minute, country, event_type)`).
2. **Batch idempotency.** Run the daily batch for day D three times, and for D+1 and D in a different order; per-partition
   `sdm util checksum` stable.
3. **Reconcile pass.** After the full replay, R10 reports at most 0.5% difference for all closed days.
4. **Reconcile detects faults.** Set the watermark lateness to 0 for an hour of data, rerun; R10 must fail and name the minute
   buckets. Restore it.
5. **Late events.** With the Lab 4 disorder model, `/dash/late` counts late events and `total_stream + late == total_input`.
6. **Search relevance spot-checks.** 20 labeled queries (you write the expected top-3 product ids from the catalog) reach at
   least 70% hit@3; typo queries `runnng shoes` return the same top result as `running shoes`.
7. **Sync.** Update the title of 1,000 random products with a unique token; at most 30 s later 95% are searchable by that token.
8. **Rebuild.** Run `rebuild-search` under 150 rps search load; error count is zero and p99 stays under 2x the S2 limit during the swap.
9. **Burst.** Replay with the 20x burst; ingestion lag returns under 60 s within 2 minutes of the burst ending; no data loss.
10. **Cold start.** Drop the OLAP store and search index, rebuild both from the landed data and Postgres; record the times.

## 7. Failure drills (required)

| Drill | Inject | Expect and record |
|---|---|---|
| D1 | Kill the stream job mid-run, restart from checkpoint or offsets | Aggregates after recovery equal an uninterrupted run (via R10); duplicate effect none |
| D2 | Stop the search cluster for 2 minutes during updates | Writes to Postgres unaffected; after recovery, search catches up via CDC offsets or diff-repair; stale window measured |
| D3 | Stall the CDC consumer for 15 minutes under write load | Retained WAL or outbox growth measured; alert threshold stated; no primary impact with a slot cap |
| D4 | Insert 100k single-row batches into the OLAP store | Part count and insert errors observed; fix applied (batching) and measured |
| D5 | Corrupt one landed daily file (truncate) | Volume check catches it; batch refuses to publish; the old partition stays visible |

## 8. Deliverables

1. Working code and a runnable `docker compose` (or scripts) plus a README with the exact commands to reproduce every SLO number.
2. `design.md` following `templates/design-doc.md`. Required content per heading:

| Heading | Must contain |
|---|---|
| 1 Summary | the headline decisions: OLAP engine, search sync method, stream-versus-batch split |
| 2 Requirements | R1-R12 and S1-S8 copied or traced; non-goals (no personalization, no multi-region) |
| 3 Estimation | events/s and bytes/day, compressed storage per year with your measured ratio, index size from a measured 500k sample extrapolated to 5M, ES shard count with reasoning, OLAP memory for the sparse index (granule count), WAL or outbox growth rate |
| 4 API | the six endpoints with parameters, errors, pagination for search (`search_after`), idempotency of event ingest |
| 5 Data model | access-pattern table; OLAP table with `ORDER BY` and partition choices and the granule evidence; ES mapping and analyzers; Postgres schema including the outbox or publication; object-store layout |
| 6 Architecture | Mermaid flow of source, log, stream, batch, OLAP, search, dashboards; sequence for the product-update-to-search path |
| 7 Trade-offs | at least four: OLAP versus Postgres (with your numbers), CDC versus outbox versus dual write, exact versus HLL for unique users, lambda versus kappa for the reconcile design, watermark lateness choice with the Lab 4 curve |
| 8 Failure analysis | table covering D1-D5 plus partition between stream job and OLAP, bad deploy to the batch, schema change in events, ES yellow cluster, object-store 503 |
| 9 Capacity plan | measured SLO results next to predictions; first bottleneck at 3x and 10x |
| 10 Rollout | backfill plan for first day, shadow mode comparing new dashboard with old, cutover |
| 11 Open questions | at least three genuine ones |
| Appendix | experiment log with commands, seeds and raw numbers |

## 9. Rubric

Score each criterion 0-3 (0 missing, 1 weak, 2 solid, 3 excellent). Total 36 points; 28 or more is passing for the module.

| Criterion | 1 (weak) | 2 (solid) | 3 (excellent) |
|---|---|---|---|
| Correctness and idempotency | Reruns change results | Replay and batch reruns identical; reconciliation exists | Plus fault-injected reconciliation proves detection; late data handled with correction or documented policy |
| OLAP design | Default table, no evidence | `ORDER BY` and partitioning chosen with granule and timing data for at least two layouts | Plus rollups with mergeable states, batching and parts behavior measured, retention by partition drop |
| Search quality | Default analyzer, anecdotal | Analyzer and BM25 choices justified by zero-result rate and labeled queries | Plus relevance blended with popularity or stock, evaluated with hit@k and a rollback path |
| Data sync and rebuildability | Dual write | CDC or outbox with measured freshness and alias-swap rebuild | Plus diff-repair job, lag alerting, WAL cap tested |
| Performance evidence | One-off timings | Open-loop `sdm load` reports for all three endpoint groups against SLOs | Plus saturation point found and explained (what breaks first) |
| Failure handling | Paper only | D1-D5 executed and logged | Plus runbook entries and alert thresholds derived from observed numbers |
| Estimation | Missing units | Derived and compared with measurements; error stated | Plus sensitivity analysis naming the 3x-wrong assumption |
| Communication | Hard to follow | Template headings complete with diagrams | A skeptical reviewer could execute and reproduce without asking questions |

## 10. Stretch goals

1. Replace the daily CSV landing with Parquet plus a manifest file and show predicate pushdown skipping row groups.
2. Add an HLL-state rollup (`uniq` states merged across hours) and compare daily uniques from merged hourly states with exact.
3. Implement a vector or "similar products" endpoint with a small HNSW index and report recall@10 against exact search at three
   `ef_search` values.
4. Add geo filter "within 5 km of a store" using geohash cells and nine-cell query, with recall measured against brute force.
5. Move to Kappa: remove the batch job as primary and use log replay for backfill; keep batch only as reconciler. Report the
   replay throughput required for a 24-hour backfill in under one hour.
6. Cost model: monthly cost at 10x scale, split into storage, compute, requests and egress; name the dominant term.
