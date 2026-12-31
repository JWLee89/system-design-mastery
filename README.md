# system-design-mastery

> **Status: work in progress.** All 18 module lessons (`README.md`) and the top-level docs are written.
> Labs, projects, drills and reviews exist for modules 00-02 and 04-11 (partially for 03, 04, 10, 11); the rest are
> being added. The `sdm` tools are partly implemented: `sdm gen` (all 11 generators), `sdm util` (histogram, checksum, wait-http, tail-lat),
> `sdm backend`, `sdm load http` and `sdm sim queue` work; `sdm load tcp`, `sdm proxy`, and `sdm sim cache|shard|replication|raft`
> are still stubs, as are the Docker Compose stacks. Check `git log` for the latest state.


A rigorous, hands-on, self-study curriculum for system design and architecture. You will not just read
about load balancers, replication lag, cache stampedes and split brain. You will generate millions of
users and requests, run real databases, proxies and queues in Docker, inject failures, measure what
happens, and write the design documents that explain it.

## Who this is for

* Software engineers (2+ years) who can build a CRUD service but cannot yet justify why a design will
  survive 100x the traffic, a dead replica, or a bad deploy.
* Engineers preparing for senior and staff design interviews who want depth behind the whiteboard answers.
* Engineers moving from application work toward platform, infrastructure or architecture roles.

It is not an introduction to programming. You should be comfortable with a shell, Git, one general-purpose
language, basic SQL, and reading HTTP traffic.

## Philosophy: measure everything, break everything, write it down

1. **Measure everything.** Every claim in this curriculum is paired with an experiment. Numbers beat
   adjectives: "p99 rose from 40 ms to 900 ms at 85% utilization" is knowledge; "it got slow" is not.
   Where a number is hardware-dependent, you measure it on your own machine and record it.
2. **Break everything.** Every lab has a "break it" step: kill a node, add latency, partition the network,
   overload a backend, corrupt a byte. Systems are understood by their failure modes, not their happy paths.
3. **Write it down.** Every module ends with a design document (see `templates/design-doc.md`). Writing is
   how you find the holes in your reasoning. Incidents you cause go into your journal in `PROGRESS.md`,
   using `templates/postmortem.md` when they were instructive.

Two supporting beliefs: there are no best designs, only designs whose trade-offs fit stated requirements;
and estimation precedes design, because the numbers decide which architecture is even plausible.

## How the repo works

```
system-design-mastery/
  README.md            this file
  ROADMAP.md           30-week day-by-day plan
  PROGRESS.md          tracking tables: copy it, tick things off, keep your incident journal
  GLOSSARY.md          150+ precise terms
  CHEATSHEET.md        latency numbers, formulas, matrices: the one-page reference
  CONVENTIONS.md       authoring conventions (curriculum authors; learners can skip)
  modules/NN-slug/     18 modules, each with README.md, labs.md, project.md, drills.md, review.md
  templates/           design-doc, ADR, postmortem, runbook, review-checklist
  tools/               `sdm`: one std-only Rust binary: data generators, load generator, toy backend,
                       fault-injecting proxy, simulators (see tools/CONTRACT.md)
  infra/               Docker Compose stacks, HAProxy/nginx/Prometheus/Grafana configs, helper scripts
  datasets/            generated data lands here (git-ignored)
```

Each module directory contains five files:

| File | Purpose |
|---|---|
| `README.md` | The lesson (4,000-7,000 words): mental models, mechanisms with real numbers, trade-off tables, failure modes, Rust examples, a day-by-day plan, anti-patterns, further reading |
| `labs.md` | 6-12 hands-on labs. Each has a goal, setup commands, tasks, what to measure, expected observations (ranges, not exact values), a "break it" step, and reflection questions |
| `project.md` | One realistic multi-session project with requirements, load profile, SLOs, milestones, acceptance tests, and stretch goals. Ends in a design document |
| `drills.md` | Back-of-envelope estimation, "what happens when X fails" reasoning, diagrams to redraw from memory. Worked answers are hidden in `<details>` |
| `review.md` | Self-check questions with answers, plus 3-5 interview-style prompts with a scoring rubric |

## Language policy

* **Exercises and projects are language-agnostic.** They are specified by observable behavior: HTTP APIs,
  SQL schemas, CLI and file formats, metrics, and measurable acceptance criteria. Build your solutions in
  any language and framework you like. Acceptance tests are run with `curl`, `sdm`, `psql` and similar tools.
* **Code examples in lesson text are Rust** (edition 2024, standard library only unless a snippet is
  explicitly marked as illustrative). They are small, compile-checked, and show a mechanism: a token bucket,
  a consistent-hash ring, a write-ahead-log append. You do not need to write Rust to complete the curriculum,
  but reading it is part of the lessons. Rust is also what the `sdm` tools are written in; you only build
  them, you never need to modify them.
* SQL, YAML, shell and configuration snippets appear where they are the natural form.

## Prerequisites and setup

| Requirement | Why | Check |
|---|---|---|
| Docker Desktop (or Docker Engine + Compose v2) with about 6 GB RAM allocated | Databases, caches, brokers, proxies run in containers | `docker compose version` |
| Rust toolchain (stable, supports edition 2024: Rust 1.85 or newer) | Build the `sdm` tools once | `cargo --version` |
| A POSIX shell, `curl`, `jq` | Glue for labs | `jq --version` |
| 20 GB free disk | Generated datasets and database volumes | `df -h .` |
| Any programming language you are productive in | Project implementations | n/a |

Database labs use `psql` and `pgbench` from inside the Postgres container, so the host needs only Docker.

### Build the tools

```sh
cd tools
cargo build --release
export PATH="$PWD/target/release:$PATH"   # add to your shell profile to make it permanent
sdm --help
```

`sdm` is std-only (no crates.io dependencies), so the build needs no network once the toolchain is
installed. If you change shells or machines, re-export `PATH`; every lab assumes `sdm` is on it.

### Start and stop infrastructure

Each stack is a separate Compose file with fixed host ports (see `infra/README.md`):

```sh
docker compose -f infra/compose/postgres.yml up -d      # start
docker compose -f infra/compose/postgres.yml down -v    # stop and delete volumes
```

Run only the stacks a lab asks for. The largest stack needs about 6 GB RAM; do not run all of them at once.

## Module map

Days are study days at 1.5-3 hours each. Lab counts are the planned targets; the module's `labs.md` is
authoritative.

| # | Module | Objective | Labs | Days |
|---|---|---|---|---|
| 00 | [Method and estimation](modules/00-method-and-estimation/) | Apply a repeatable design method; produce defensible back-of-envelope numbers | 6 | 5 |
| 01 | [Networking and web fundamentals](modules/01-networking-and-web-fundamentals/) | Reason about DNS, TCP, TLS, HTTP/1.1-3, proxies and CDNs, and measure their latency costs | 8 | 7 |
| 02 | [Performance, queueing and load testing](modules/02-performance-queueing-and-load-testing/) | Predict and measure latency under load; run correct (open-loop) load tests | 9 | 7 |
| 03 | [Data modeling and database design](modules/03-data-modeling-and-database-design/) | Build ERDs, normalize and denormalize deliberately, and defend the trade-offs | 7 | 9 |
| 04 | [Databases deep dive](modules/04-databases-deep-dive/) | Explain and measure storage engines, indexes, transactions, MVCC and query plans | 10 | 10 |
| 05 | [Scaling databases and consistency](modules/05-scaling-databases-and-consistency/) | Operate replication, sharding and failover; choose among NoSQL families | 10 | 10 |
| 06 | [Caching](modules/06-caching/) | Choose cache patterns, size caches from traces, and survive stampedes and invalidation bugs | 8 | 7 |
| 07 | [Load balancing and traffic management](modules/07-load-balancing-and-traffic-management/) | Configure L4/L7 balancing, health checks, rate limiting and traffic shaping | 8 | 7 |
| 08 | [Async processing, messaging and event-driven design](modules/08-async-messaging-and-event-driven/) | Design queues, logs, outbox/idempotency and delivery semantics that hold under failure | 9 | 9 |
| 09 | [Distributed systems theory and coordination](modules/09-distributed-systems-theory/) | Apply time, ordering, consensus, quorum and CAP/PACELC reasoning to real designs | 8 | 9 |
| 10 | [Reliability and failure handling](modules/10-reliability-and-failure-handling/) | Build timeouts, retries, breakers, bulkheads and degradation; run game days | 10 | 8 |
| 11 | [Architecture styles and API design](modules/11-architecture-styles-and-api-design/) | Choose monolith/services/events; design stable, evolvable APIs | 6 | 7 |
| 12 | [Observability and operations](modules/12-observability-and-operations/) | Instrument with metrics, logs, traces; define SLOs and alerts; write runbooks | 8 | 7 |
| 13 | [Security, privacy and multi-tenancy](modules/13-security-and-multitenancy/) | Threat-model a design; apply authN/Z, encryption, tenant isolation and privacy controls | 6 | 6 |
| 14 | [Storage, search and data processing](modules/14-storage-search-and-data-processing/) | Use object stores, search indexes, streaming and batch pipelines appropriately | 8 | 8 |
| 15a | [Case studies I: core product designs](modules/15a-case-studies-core/) | Design URL shortener, feed, chat, payments and similar systems end to end | 6 | 10 |
| 15b | [Case studies II: advanced and infrastructure designs](modules/15b-case-studies-advanced/) | Design infrastructure-grade systems (KV store, queue, rate limiter service, etc.) | 6 | 8 |
| 16 | [Capstones, design reviews and interview practice](modules/16-capstones-and-design-practice/) | Deliver full designs under constraints; review others' designs; practice timed interviews | 6 | 12 |
| | **Total** | | **139** | **146** |

146 study days at 5 study days per week is 29 weeks plus a final week; see [ROADMAP.md](ROADMAP.md).

### Dependency graph

An arrow `A --> B` means "do A before B". Dashed arrows are soft dependencies (helpful, not required).

```mermaid
flowchart TD
  M00[00 Method and estimation]
  M01[01 Networking and web]
  M02[02 Performance and queueing]
  M03[03 Data modeling]
  M04[04 Databases deep dive]
  M05[05 Scaling databases]
  M06[06 Caching]
  M07[07 Load balancing]
  M08[08 Async and messaging]
  M09[09 Distributed theory]
  M10[10 Reliability]
  M11[11 Architecture and APIs]
  M12[12 Observability]
  M13[13 Security and tenancy]
  M14[14 Storage, search, processing]
  M15A[15a Case studies I]
  M15B[15b Case studies II]
  M16[16 Capstones]

  M00 --> M01
  M00 --> M02
  M01 --> M02
  M00 --> M03
  M03 --> M04
  M04 --> M05
  M02 --> M06
  M04 --> M06
  M01 --> M07
  M02 --> M07
  M05 --> M08
  M07 --> M08
  M05 --> M09
  M08 --> M09
  M07 --> M10
  M09 --> M10
  M08 --> M11
  M10 --> M11
  M02 --> M12
  M10 --> M12
  M11 --> M13
  M12 -.-> M13
  M08 --> M14
  M09 -.-> M14
  M06 --> M15A
  M11 --> M15A
  M12 --> M15A
  M13 --> M15A
  M14 --> M15A
  M15A --> M15B
  M09 -.-> M15B
  M15A --> M16
  M15B --> M16
```

The order in `ROADMAP.md` follows module numbers, which is a valid topological order of this graph. If you
only have time for a subset, the shortest useful path to design competence is
00, 02, 03, 04, 05, 06, 07, 08, 10, 15a, 16.

## How to study a module

1. **Read the lesson (README.md)** in the chunks its day-by-day plan suggests. Redraw each diagram from
   memory before moving on.
2. **Do the labs in order.** Run them; do not read-only. For each lab, write your prediction before you run it
   (a number or a range), then compare. A wrong prediction is the most valuable output of a lab.
3. **Always do the "break it" step.** It is where the lesson becomes durable.
4. **Do the drills** (`drills.md`) with a timer and no references. Check against the worked answers, and
   record your score in `PROGRESS.md`.
5. **Build the project** (`project.md`) in your language of choice. Meet the acceptance tests with
   measurements, not assertions. Finish with a design document using `templates/design-doc.md`.
6. **Self-check** with `review.md`. Anything you miss goes into a "gaps" list; revisit it at the weekly review.
7. **Journal** incidents (anything that surprised you or broke unexpectedly) in `PROGRESS.md`. Re-read the
   journal every four weeks.

Rules of thumb: if a lab takes more than twice its stated time, stop and read the module's troubleshooting
notes or reduce the data size (`--count 100k` instead of `1m`); never skip the design document; never
accept a result you cannot explain.

## Using the `sdm` tools

The full contract is in `tools/CONTRACT.md`. Summary:

| Command | What it does | Typical use |
|---|---|---|
| `sdm gen <kind>` | Streams deterministic synthetic data (users, products, orders, events, metrics, URLs, keys, messages, graphs, request traces) as csv/ndjson/sql/tsv; constant memory, so 100M rows is fine | Seed databases, build cache traces, produce replayable request traces |
| `sdm load http` | Open-loop HTTP load generator that measures latency from the intended send time (no coordinated omission) | Load tests, spike tests, comparing configurations |
| `sdm load tcp` | Same for raw TCP echo | Protocol-level experiments |
| `sdm backend` | Configurable toy HTTP server: latency distributions, error rate, concurrency limit, failure modes; reconfigurable at runtime | Load balancing, retries, overload, failure labs |
| `sdm proxy` | Fault-injecting TCP proxy: latency, drops, blackholes, partitions, bandwidth limits | Timeouts, partitions, retries for HTTP, Postgres, Redis, Kafka |
| `sdm sim ...` | Deterministic simulators: queues, caches, sharding, replication quorums, Raft | Check theory against measurement |
| `sdm util ...` | Histograms, tail-latency windows, order-independent checksums, `wait-http` | Analysis and scripting |

All generators are deterministic given `--seed` (default 42). Labs always pass an explicit seed so results
are reproducible. Sizes accept `k`, `m`, `b` suffixes (`--count 5m`); durations accept `ms`, `s`, `m`.

### 10-minute quickstart: 1M users and a load test

This shows the whole philosophy in miniature: generate, run, measure, predict with theory, break.

**Minute 0-2: build and generate one million users.**

```sh
cd tools && cargo build --release && export PATH="$PWD/target/release:$PATH" && cd ..
sdm gen users --count 1m --seed 42 --format csv --out datasets/users-1m.csv
wc -l datasets/users-1m.csv            # 1,000,001 (header + 1M rows)
head -3 datasets/users-1m.csv
```

Generation streams, so memory stays flat. Expect the file to be on the order of 100 MB and generation to take
seconds on a modern laptop (hardware-dependent; note your time).

Check the skew you asked for: plans are about 90/9/1 percent free/pro/enterprise.

```sh
# plan is column 5; skip the header
tail -n +2 datasets/users-1m.csv | cut -d, -f5 | sort | uniq -c
```

**Minute 2-4: start a backend with a known capacity.**

```sh
sdm backend --port 9000 --name b1 &
sdm util wait-http http://localhost:9000/health --timeout 30s
curl -s -X POST http://localhost:9000/__admin/config \
  -d '{"latency_ms":{"dist":"exp","mean":20},"max_concurrent":8,"queue_len":16}'
```

Theory: mean service time 20 ms with 8 concurrent slots gives a capacity of about 8 / 0.020 = 400 requests
per second. Write down your prediction for where latency begins to explode.

**Minute 4-7: load test below and above capacity.**

```sh
# 200 rps: about 50% utilization. Expect fast, all 2xx.
sdm load http --url http://localhost:9000/ --rps 200 --duration 20s --warmup 3s --report text

# 600 rps: 150% of capacity. Expect queueing, then 503s from the bounded queue.
sdm load http --url http://localhost:9000/ --rps 600 --duration 20s --warmup 3s --report text
```

What to look for: at 200 rps, p50 close to 20 ms and a modest p99 (a few times the mean, because service times
are exponential). At 600 rps, `status_counts` shows 503s, achieved 2xx throughput plateaus near 400 rps, and
latency percentiles jump to queue-bounded values. The generator is open-loop: it keeps sending at 600 rps even
though the server is struggling, which is how real clients behave and why the numbers are honest.

**Minute 7-9: compare with theory.**

```sh
sdm sim queue --arrival-rate 200 --service-rate 50 --servers 8 --service-dist exp --duration 60s
sdm sim queue --arrival-rate 380 --service-rate 50 --servers 8 --service-dist exp --duration 60s
```

The simulator models the same M/M/8 system (service rate per slot is 1/0.020 = 50/s). Compare simulated
mean and p99 wait with what `sdm load` measured. Then try `--arrival-rate 380` against the real backend:
at 95% utilization, tail latency is many times higher than at 50%. That is the hockey stick, and it is the
subject of module 02.

**Minute 9-10: break it and clean up.**

```sh
curl -s -X POST http://localhost:9000/__admin/config -d '{"error_rate":0.2}'
sdm load http --url http://localhost:9000/ --rps 100 --duration 10s --report text   # ~20% 500s
curl -s http://localhost:9000/__admin/stats
kill %1
```

You have now generated a dataset, driven a server past its capacity, validated against a model, and injected a
fault. Every module repeats this loop at larger scale and with real databases, caches and brokers.

If a command fails because a flag differs from this text, `tools/CONTRACT.md` and `sdm <cmd> --help` win.

## Where to start

Start with `modules/00-method-and-estimation/README.md`. Then follow [ROADMAP.md](ROADMAP.md). Copy the
tables from [PROGRESS.md](PROGRESS.md) into your own notes (or fork the repo and edit in place), and keep
[CHEATSHEET.md](CHEATSHEET.md) and [GLOSSARY.md](GLOSSARY.md) open while you work.

## Contributing and corrections

Found an error in a number, a claim or a lab? Open an issue with the module, the section, what you
observed, and how you measured it. A claim that cannot be reproduced on your machine is a bug in the
curriculum or an environmental difference worth documenting.

## License

MIT. See [LICENSE](LICENSE). Copyright (c) 2026 Jay Lee.
