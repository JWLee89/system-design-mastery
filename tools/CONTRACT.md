# `sdm`: the system-design-mastery toolbox (CLI contract)

One Rust binary, std-only (no crates.io), edition 2024, in `tools/` (`cargo build --release`, binary
`tools/target/release/sdm`). Every subcommand is deterministic given `--seed` (default 42). All generators
**stream** (constant memory) so `--count 100000000` works, and write to stdout or `--out FILE` (`-` = stdout).
Sizes accept suffixes `k`, `m`, `b` (thousand, million, billion): `--count 5m`. Durations: `500ms`, `30s`, `5m`.
`sdm <cmd> --help` prints usage. Exit code 0 on success, 2 on usage error, 1 on runtime error.

## `sdm gen`: synthetic data

Common flags: `--count N`, `--seed S`, `--format csv|ndjson|sql|tsv` (default csv), `--out PATH`, `--header/--no-header`
(csv/tsv), `--table NAME` (sql: emits batched multi-row `INSERT ... VALUES` statements, 1000 rows per statement),
`--start-id N` (default 1).

| Subcommand | Rows | Columns (in order) | Notes |
|---|---|---|---|
| `gen users` | users | `id,username,email,country,plan,created_at,last_login_at,is_active` | `country` ISO-3166 alpha-2 drawn from a skewed table (`--country-skew zipf:1.1`); `plan` in `free,pro,enterprise` (default 90/9/1 %); timestamps ISO-8601 UTC within `--since 2020-01-01 --until 2026-01-01`; emails unique |
| `gen products` | products | `id,sku,title,category,price_cents,currency,stock,created_at` | `--categories 50`; price log-normal |
| `gen orders` | orders | `id,user_id,status,total_cents,currency,created_at` | `--users N` (user id range), `--user-skew zipf:S|uniform` (heavy buyers); status in `pending,paid,shipped,delivered,cancelled,refunded` |
| `gen order-items` | order lines | `order_id,line_no,product_id,quantity,unit_price_cents` | `--orders N --products M --items-per-order mean:3` ; `--product-skew zipf:S` |
| `gen events` | clickstream | `ts,user_id,session_id,event_type,page,device,country,latency_ms` | `--rate-per-sec R` to space timestamps; `--burst "at=10m,len=30s,x=20"` injects a traffic spike; event_type in `view,click,search,add_to_cart,purchase` |
| `gen metrics` | time series | `ts,host,metric,value` | `--hosts H --metrics M --interval 10s`; includes diurnal seasonality and optional `--anomaly "host=h3,at=2h,len=10m,kind=spike|drop|stuck"` |
| `gen urls` | URL-shortener corpus | `id,code,long_url,created_at,owner_id` | `code` base62 of length 7; `--dup-rate 0.1` repeats long URLs |
| `gen keys` | key access trace | `ts_offset_ms,op,key` | `--keyspace K --dist zipf:S|uniform|latest|hotset:frac:prob --read-ratio 0.95`; for caching/sharding labs |
| `gen messages` | chat messages | `id,room_id,sender_id,ts,body_len,body` | `--rooms R --users U --room-skew zipf:S` |
| `gen graph` | follow graph edges | `follower_id,followee_id,created_at` | `--users N --avg-follows F --followee-skew zipf:S` (celebrity accounts); for feed fan-out labs |
| `gen tree` | complete F-ary tree | `id,parent_id,name,depth` | `--nodes N --fanout F` (default 3); root has NULL parent; node i has parent `(i-2)/F+1`; csv/sql/ndjson |
| `gen trace` | request trace for replay | `ts_offset_ms,method,path,body_len,user_id` | `--kind shortener|feed|catalog|chat|payments`, `--rate-per-sec`, `--duration`; consumable by `sdm load http --trace` |

Statistical guarantees (documented in `sdm gen --help`): zipf sampling uses rejection-inversion; given the same
`--seed` output is byte-identical across runs and platforms.

## `sdm load`: load generation

`sdm load http --url URL [options]` is an **open-loop** generator (requests are *scheduled* at the target
rate regardless of response times, so slow servers do not hide queueing: avoids coordinated omission).
Latency is measured from the **intended** send time.

Options: `--rps R` (constant) or `--rps-profile "0s:100,30s:500,60s:100"` (piecewise-linear ramps),
`--duration D`, `--concurrency C` (max in-flight; default 256; excess scheduled requests count as `dropped_client`),
`--method M`, `--path-file F` (one path per line; uniform pick) or `--trace FILE` (from `gen trace`),
`--body-file F`, `--header "K: V"` (repeatable), `--timeout 2s`, `--warmup 5s` (excluded from stats),
`--keepalive on|off` (default on), `--report json|text` (default text), `--interval 1s` (prints per-interval stats),
`--out FILE`.
Retries: `--retry N` (alias `--retries`), `--retry-backoff exp:BASE_MS:MAX_MS[:jitter]`, `--retry-budget FRACTION|PCT%` (retries <= fraction of first attempts, global), `--retry-on 5xx,timeout,reset,connect,other,<code>` (default `5xx,timeout,reset`). Latency spans intended send to final outcome (backoff included); `--out` lines gain `attempts`.

Report fields: `sent, completed, ok_2xx, status_counts{code:n}, errors{timeout,connect,reset,other},
dropped_client, attempts, retries, retry_budget_exhausted, achieved_rps, latency_ms{min,mean,p50,p90,p99,p999,max}` (log-bucketed histogram, <=1% error),
plus per-interval series. `sdm load tcp --addr HOST:PORT --payload-file F` provides the same for raw TCP echo.
`sdm load sql` is NOT provided (use `pgbench`/language clients); labs state this.

## `sdm backend`: configurable toy HTTP server (for LB, retry, overload, failure labs)

`sdm backend --port P [--name NAME]` serves HTTP/1.1. Behaviour is configurable at start **and at runtime** via
`POST /__admin/config` (JSON body with any subset of the keys) and inspected with `GET /__admin/stats`.

Config keys: `latency_ms {dist: const|exp|lognormal|bimodal, mean, p99_factor}`, `error_rate` (0-1, returns 500),
`max_concurrent` (extra requests wait in a bounded queue of `queue_len`, overflow returns 503),
`cpu_ms` (busy-spin per request), `fail_mode` (`none|hang|reset|slow_start|crash_after:N`), `healthy` (controls `GET /health`).
`--fault-schedule "0s:healthy,30s:error_rate=0.5,60s:healthy"` (or a FILE of such entries) applies timed config changes through the same path as `POST /__admin/config`: `healthy` restores the startup config, otherwise `key=value` pairs (joined by `;`, e.g. `30s:error_rate=0.5;latency_ms=200`) are applied on top of the startup config.
Endpoints: `GET /` echoes `{name, pid, in_flight, served}`; `GET /work?ms=N` sleeps N ms; `GET /health`; `/__admin/*`.
Response header `X-Backend: NAME`. Stats: served, in_flight, queue_depth, rejected, p50/p99 service time.

## `sdm proxy`: fault-injecting TCP proxy

`sdm proxy --listen :P --upstream HOST:PORT [--admin :AP]` forwards TCP bytes. Faults set at start or at runtime with
`POST /faults` on the admin port: `latency_ms`, `jitter_ms`, `drop_rate` (close connection mid-stream),
`blackhole` (accept and never forward), `refuse` (close immediately), `bandwidth_kbps`, `corrupt_rate` (flip a byte),
`after_bytes_close` (cut after N bytes), `partition: true` (blackhole new and existing). `--fault-schedule` works as for `sdm backend` using the fault keys (`10s:latency_ms=200;drop_rate=0.1`, `healthy` restores startup faults). `GET /faults` shows state,
`DELETE /faults` clears. Used for latency, partition, timeout and retry labs for HTTP, Postgres, Redis and Kafka.

## `sdm sim`: deterministic simulators (to check theory against measurement)

* `sdm sim queue --arrival-rate L --service-rate MU --servers C [--service-dist exp|const|lognormal:SIGMA]
  [--queue-limit K] --duration D` : discrete-event M/M/c, M/G/c, M/M/c/K. Prints utilization, mean/p50/p99
  wait and sojourn time, drop rate. Used to verify Little's law and the hockey-stick curve.
* `sdm sim cache --policy lru|lfu|fifo|clock|random|2q|arc --capacity N --trace FILE` : hit ratio, plus
  `--sweep "100,1000,10000"` to produce a hit-ratio curve from a `gen keys` trace.
* `sdm sim shard --nodes N --scheme mod|range|consistent|rendezvous|jump [--vnodes V] --keys K [--dist zipf:S]
  [--add-node | --remove-node I]` : load imbalance (max/mean, stddev) and fraction of keys that move on a
  topology change.
* `sdm sim replication --replicas N --w W --r R --failure-rate F [--mttr D] --duration D` : quorum availability and
  stale-read probability under random node failures.
* `sdm sim raft --nodes N --duration D [--partition "at=5s,len=3s,groups=1|2,3"] [--seed S]` : prints
  elections, terms, leader changes, committed entries, and any safety violation (should be none).

## `sdm util`

* `sdm util histogram FILE|-`  : reads one number per line, prints percentiles.
* `sdm util tail-lat --window 1s` : reads `load --out` JSON-lines and prints per-window percentiles.
* `sdm util checksum FILE [--skip-header] [--columns N,M]` : `--columns` hashes only those 1-based CSV columns (column order in the flag is irrelevant; plain comma split, no quoting). Order-independent row checksum (xor of per-row hashes) for verifying that
  data survived replication/migration/failover.
* `sdm util slo [FILE|-] [--latency-ms T] [--good-status 2xx] [--target 0.999]` : reads `load --out` JSON lines (warmup skipped; transport errors are bad) or one latency per line; prints total/good/bad counts, SLI, budget consumed, burn rate.
* `sdm util burn --slo 0.999|99.9 (--error-ratio E | --file F [--interval 1m]) [--window 30d]` : burn rate = E/(1-SLO), time to exhaust the budget, fast (1h, 14.4x) and slow (6h, 6x) alert verdicts (FILE = per-interval ratios; windows are trailing means).
* `sdm util wait-http URL --timeout 30s` : block until a URL returns 2xx (for scripts).

## Compatibility rules
* Output formats are stable; columns never reorder. New flags may be added, existing flags never change meaning.
* Labs must pass explicit `--seed` values so results are reproducible; document the seed in the lab.

## Implementation notes
* `sdm proxy` latency is applied per chunk in each direction, so one request plus its response costs at least 2x `latency_ms`.
* `sdm sim replication`: `--failure-rate` is per node per second; `--mttr` is mean time to repair.
* `sdm load tcp` implements `--addr --payload-file --rps/--rps-profile --duration --concurrency --warmup --timeout --keepalive --report --interval --out`; only these. Check `scripts/check_sdm_flags.py` for flags used in module docs that the CLI lacks.
