# Module 01 project: an HTTP/1.1 server, a connection pool, and a global delivery design for a news site

Estimated effort: 5 sessions of 2-3 hours (about 12-15 hours). You may use **any language** and any standard library or
third-party libraries **except** an HTTP server/client framework for the parts you are asked to build: the point is to
write the protocol handling and the pool yourself. Everything is specified by behaviour (HTTP on the wire, CLI flags,
JSON files, metrics) and checked by scripts using `curl`, `nc`, `jq`, `sdm` and `psql`.

Read `README.md` Sections 3, 6, 7, 9 first. Reuse labs 2, 3, 5, 7 and 8 as measurement recipes.

---

## 1. Scenario

**Meridian Daily** is a news site with readers on four continents. Today everything runs from one region (US East).
Editors are complaining that the site is slow in Asia, and during the last big story the single origin fell over
because the front page and the top articles were requested far faster than the origin could render them.

You have two jobs:

1. **Build and measure the core**: a minimal HTTP/1.1 origin server (the "article server") and a client-side connection pool, and use them to
   quantify what connection reuse is worth, and how pooling and idle timeouts fail.
2. **Design the delivery**: write a design document for serving Meridian Daily globally: DNS and traffic steering, TLS termination, CDN
   caching, origin shielding, real-time updates for live blogs, failure behaviour and capacity. Back its numbers with your measurements.

### Inputs for the design (treat as given facts, reproduce them in your Estimation section)

| Input | Value |
|---|---|
| Daily active users (DAU) | 20 million |
| Page views per user per day | 8 |
| Traffic by region | North America 35%, Europe 30%, Asia-Pacific 25%, rest 10% |
| Peak-to-average ratio, normal day | 3x; breaking-news peak 5x average |
| HTML article page | 100 KB uncompressed, 25 KB gzip; per-page requests: 1 HTML + 30 sub-resources |
| Bytes per page view on the wire (cold browser cache) | 1.5 MB; warm cache: 0.3 MB; assume 40% of views are cold |
| Content | 5,000 new articles/day; 200,000 articles are "hot" (last 30 days); 2,000,000 in the archive |
| Front page and section pages | updated every 30-60 s while news is breaking; must appear within 60 s of publish at p99 |
| Origin render cost | 15 ms CPU per HTML page (measure your own server's cost for the benchmark) |
| Reader RTT to the origin region | NA 40-80 ms, EU 90-110 ms, APAC 180-250 ms |
| Reader RTT to the nearest edge | 10-30 ms |
| Live blogs | 50,000 concurrent readers on the biggest live blog; one update per 10-30 s |

---

## 2. Requirements

### 2.1 The article server (any language)

CLI (flags are mandatory, spelling exact):

```
./server --port 8100 [--idle-timeout-ms 5000] [--max-header-bytes 8192] [--body-bytes 20000] [--delay-ms 0] [--max-conns 10000]
```
(Wrap your own binary or script so that `./server ...` works.)

| ID | Requirement (testable) |
|---|---|
| S1 | `GET /healthz` returns `200`, body `ok`, `Content-Length: 2`. |
| S2 | `GET /article/{id}` with `id` an integer in 1..2,000,000 returns `200` with a body of **exactly** `--body-bytes` bytes, deterministic per id (two fetches are byte-identical, different ids differ), headers `Content-Type: text/html; charset=utf-8`, `Content-Length`, `ETag: "a<id>"`, `Cache-Control: public, max-age=60, stale-while-revalidate=30`. |
| S3 | Unknown ids (0, 2,000,001, non-numeric) return `404`; methods other than GET/HEAD on `/article/*` return `405` with an `Allow: GET, HEAD` header. |
| S4 | `If-None-Match` equal to the ETag returns `304` with no body and no `Content-Length` mismatch. |
| S5 | `HEAD` returns the same headers as `GET` (including `Content-Length`) and **no** body. |
| S6 | `POST /echo` returns the request body unchanged with status `200`; supports `Content-Length` bodies and `Transfer-Encoding: chunked` request bodies; a declared `Content-Length` above 1 MiB returns `413` without reading the body. |
| S7 | Connections are persistent by default for HTTP/1.1. `Connection: close` in the request makes the server answer with `Connection: close` and close. HTTP/1.0 requests are closed after the response unless `Connection: keep-alive` is sent. |
| S8 | A connection idle for `--idle-timeout-ms` (+/- 100 ms) is closed by the server, with nothing written. "Idle" counts from the last response byte (or from accept, if no request has arrived). |
| S9 | Framing safety: both `Content-Length` and `Transfer-Encoding` present: `400` and close. Malformed request line: `400`. Header block larger than `--max-header-bytes`: `431`. HTTP version other than 1.0/1.1: `505`. HTTP/1.1 without `Host`: `400`. |
| S10 | Pipelined requests (several requests in one TCP segment) are answered in order, each exactly once. |
| S11 | `--delay-ms N` delays every `/article/*` response by N ms without blocking other connections (use it to keep many connections busy). |
| S12 | `GET /metrics` returns plain-text lines `name value`: `connections_accepted_total`, `connections_active`, `requests_total`, `requests_reused_total` (requests that were not the first on their connection), `idle_closed_total`, `bytes_out_total`, `status_2xx_total`, `status_4xx_total`, `status_5xx_total`. Requests to `/metrics` itself are **not** counted. |
| S13 | `--max-conns` is enforced: connection number max+1 is accepted and immediately closed after a `503` (document your choice if you prefer to stop accepting; the metrics must show it). |
| S14 | On `SIGTERM`: stop accepting, finish in-flight requests, close idle connections within 1 s, exit with status 0 within 5 s. No in-flight request fails. |
| S15 | Resource use: holding 1,000 idle keep-alive connections adds less than 100 MB resident memory (measure with `ps -o rss=` or `docker stats`). |

### 2.2 The pool client `poolbench` (any language)

CLI:

```
./poolbench --target HOST:PORT --paths FILE --requests N --concurrency C \
  --pool-size P --max-idle-age-ms A --acquire-timeout-ms T --connect-timeout-ms 1000 \
  [--retry-stale on|off] [--think-ms M] [--out result.json]
```
`--paths` is a file with one path per line, chosen uniformly at random per request. `--concurrency` is the number of closed-loop workers (each issues the next request after
the previous finishes, plus `--think-ms` of sleep).

| ID | Requirement (testable) |
|---|---|
| P1 | Uses at most `--pool-size` connections at once; a worker that cannot get one waits at most `--acquire-timeout-ms`, then the request counts as `acquire_timeouts` (not as a server error). |
| P2 | Reuses idle connections most-recently-used first; closes idle connections older than `--max-idle-age-ms` at checkout; never pipelines. |
| P3 | Frames every response fully (`Content-Length`, chunked, or until close for HTTP/1.0 responses; HEAD and 304 have no body) before returning the connection; a connection with unread bytes or `Connection: close` is closed, not reused. |
| P4 | `--retry-stale on`: if a **reused** connection fails (reset or EOF) before any response byte arrives, retry **once** on a fresh connection, only for GET and HEAD. Count each in `stale_retries`. With `off`, no retry. |
| P5 | Sends each request with a single write and sets TCP_NODELAY. Uses a connect timeout and a total request deadline of 5 s. |
| P6 | Writes `result.json` with: `requests`, `ok`, `errors{connect,reset,timeout,other}`, `acquire_timeouts`, `stale_retries`, `connections_opened`, `reuse_ratio` (= `1 - connections_opened/ok`), `latency_ms{p50,p99,max}`, `acquire_wait_ms{p50,p99}`, `pool_in_use_max`, `throughput_rps`. |

### 2.3 Benchmark requirements

| ID | Requirement |
|---|---|
| B1 | Keep-alive on vs off at four injected latencies (0, 25, 50, 100 ms via `sdm proxy`), for **both** your server and `sdm backend` as a reference. Report p50/p99/throughput, and compare to the RTT-count model (predict before measuring). |
| B2 | Reproduce ephemeral-port exhaustion with a narrowed port range and verify `ports / 60 s` within 25%. |
| B3 | Reproduce the idle-timeout race: server `--idle-timeout-ms 2000`, pool `--max-idle-age-ms` 5000 vs 1500, `--think-ms` 2500, retry on and off. |
| B4 | Pool-size sweep (1, 2, 4, 8, 16, 32, 64) with `--delay-ms 25`: throughput vs Little's law prediction. |
| B5 | Every benchmark has a written prediction, the command, the seed or inputs, the raw result and a one-paragraph explanation of any gap larger than 25%. |

### 2.4 Design-document requirements

| ID | Requirement |
|---|---|
| D1 | `design.md` uses the headings of `templates/design-doc.md` (sections 1-11 plus Appendix) and fills every one (or states "Not applicable because ..."). |
| D2 | Estimation derives, with units and assumptions: page views/s (average and peak), edge requests/s, edge egress in Gbps, origin requests/s for HTML under three hit-ratio scenarios, and the number of origin instances using **your measured** per-instance rps. |
| D3 | Chooses and justifies, with alternatives compared in tables: traffic steering (GeoDNS vs anycast vs both), TLS termination point, cache key and `Vary` policy, TTL and purge strategy (front page vs article vs static assets), shield/tiered caching, request coalescing, `stale-while-revalidate`/`stale-if-error`. |
| D4 | Specifies the real-time live-blog delivery mechanism (SSE vs WebSocket vs polling) with connection-count, heartbeat interval vs idle timeouts on the path, and reconnect-storm mitigation (backoff with jitter, drain on deploy). |
| D5 | Failure analysis covers at least: origin down, one region of PoPs down, DNS provider outage, purge-all mistake, cache poisoning via unkeyed header, thundering herd after recovery, TLS certificate expiry, and a slow (not dead) origin. Each has detection, blast radius, mitigation. |
| D6 | The capacity plan gives first-bottleneck and headroom, and includes a table comparing predicted and measured numbers from your benchmarks and the Lab 7 edge simulation. |
| D7 | Includes a Mermaid diagram of the request path (user, DNS, edge, shield, origin), a sequence diagram of a cache miss, and a real ERD for the content model with cardinalities and keys (article, author, section, revision, asset). |
| D8 | Rollout plan: DNS weighted shift (e.g., 1%, 10%, 50%, 100%), TTL pre-lowering schedule, rollback criteria with metrics. |

---

## 3. Load profile

Prepare the data once (quick path 1M requests; full path 20M or 100M for the cache-sizing simulations):

```sh
mkdir -p ~/sdm-m01-project && cd ~/sdm-m01-project
sdm gen keys --keyspace 1000000 --dist zipf:1.1 --read-ratio 1.0 --count 1m --seed 101 --no-header --out keys-1m.csv
cut -d, -f3 keys-1m.csv | sed 's/[^0-9]//g' | awk '{printf "/article/%d\n", $1 + 1}' > paths-1m.txt
head -c 300 paths-1m.txt                                    # sanity: all ids within 1..2,000,000
# full path: --count 20m (about 300-500 MB) or --count 100m (about 2 GB); streamed, so constant memory
```
The Zipf(1.1) skew matches a news site: a small head of articles takes most of the traffic. Build a second, hot-only path file for the "breaking story" test:

```sh
head -n 1000 paths-1m.txt | sort | uniq -c | sort -rn | head -n 20 | awk '{print $2}' > paths-hot20.txt
```

Standard runs (all against `http://127.0.0.1:8100` unless noted; `--warmup 5s` excludes cold effects):

| Name | Command | Purpose |
|---|---|---|
| L1 steady, keep-alive | `sdm load http --url http://127.0.0.1:8100 --path-file paths-1m.txt --rps 5000 --duration 60s --warmup 5s --keepalive on --timeout 2s --report json --out l1.json` | SLO-2 |
| L2 steady, no keep-alive | `sdm load http --url http://127.0.0.1:8100 --path-file paths-1m.txt --rps 1000 --duration 60s --warmup 5s --keepalive off --timeout 2s --report json --out l2.json` | SLO-3 |
| L3 breaking-news spike | `sdm load http --url http://127.0.0.1:8100 --path-file paths-hot20.txt --rps-profile "0s:500,30s:500,40s:5000,100s:5000,110s:500" --duration 120s --timeout 2s --interval 5s --report json --out l3.json` | 10x spike on 20 hot URLs |
| L4 distance | start `sdm proxy --listen :8101 --upstream 127.0.0.1:8100 --admin :8102`, inject latency with `curl -s -X POST localhost:8102/faults -d '{"latency_ms":25}'`, point the load at port 8101 | B1 |
| L5 reference | `sdm backend --port 8200 --name ref`; same commands against 8200 | calibration |
| L6 edge simulation | the nginx edge of Lab 7, in front of your server (set its `upstream` to your server) | validates D2, D6 |

Calibrate first: run L1 against `sdm backend` (latency 0) and note its p99 and CPU; your server is judged against that reference, not an absolute number.

---

## 4. SLOs

Absolute numbers are for a laptop-class machine, loopback network, `--body-bytes 20000`. **They are hardware-dependent**: if the reference
(`sdm backend`) cannot meet an SLO on your machine, scale the target by the ratio and write the scaling in your report.

| SLO | Target | Measured with |
|---|---|---|
| SLO-1 correctness | 100% of acceptance tests A1-A16 pass | `accept.sh` |
| SLO-2 throughput with keep-alive | L1: 0 errors, `dropped_client = 0`, p99 <= 10 ms (and <= 5x the reference's p99) | `jq '.latency_ms.p99, .errors, .dropped_client' l1.json` |
| SLO-3 no-keep-alive | L2: 0 `errors.connect`, p99 <= 30 ms, TIME_WAIT sockets do not exhaust ports | `jq` on `l2.json`; `ss -s` |
| SLO-4 spike | L3: no 5xx and no timeouts at the 5,000 rps plateau on hot URLs; p99 <= 50 ms | `jq` on `l3.json` |
| SLO-5 memory | S15 (< 100 MB for 1,000 idle connections) | `ps -o rss=` before/after |
| SLO-6 pool | `reuse_ratio >= 0.99` at `--pool-size 32 --concurrency 32 --requests 20000`; with `--retry-stale on` the idle-race test (B3) has 0 errors | `result.json` |
| SLO-7 shutdown | S14: 0 reset/timeout errors during SIGTERM under load; exit within 5 s | A15 |
| SLO-8 predictions | Each benchmark prediction is within 25% of measurement, or the gap is explained quantitatively | `bench/REPORT.md` |

Design SLOs for Meridian Daily (copy into the design doc's non-functional requirements; justify any you change):

| Target | Value |
|---|---|
| TTFB at p75 for cached HTML, every region | <= 200 ms (hit at the nearest PoP, warm connection) |
| Edge HTML request hit ratio | >= 98% (front page and top articles >= 99.5%) |
| Static asset hit ratio | >= 99.5% |
| Publish-to-visible at p99 | <= 60 s |
| Availability of article reads | 99.95% monthly, measured at the edge, counting stale responses as success |
| Origin survives | an origin outage of 30 minutes with no user-visible error on cached content |
| Live blog | update delivered to 99% of 50,000 readers within 5 s |

---

## 5. Milestones

| # | Session | Milestone | Done when |
|---|---|---|---|
| M1 | 1 | Server core: S1-S6 | A1-A7 pass; `curl -v` shows keep-alive reuse; response bytes identical to `sdm backend` for headers it also emits |
| M2 | 2 | Server hardening and operations: S7-S15 | A8-A16 pass; SLO-5 measured; SIGTERM test green; `/metrics` counters verified by test |
| M3 | 3 | `poolbench`: P1-P6 | A17-A20 pass; JSON schema as specified; reuse and stale-retry behaviours observed against your server **and** `sdm backend` |
| M4 | 3-4 | Benchmarks B1-B5 | `bench/REPORT.md` has four tables (B1-B4), predictions, raw JSON committed, gaps explained; SLO-2..4 and SLO-6 results recorded |
| M5 | 4-5 | Design doc draft | `design.md` has all sections with estimation numbers and the three trade-off tables; reviewed by you against `templates/review-checklist.md` |
| M6 | 5 | Validate and finish | Lab 7 edge run reproduces your hit-ratio predictions within 5 points; failure table has "Tested?" filled for at least 4 rows (with commands); open questions listed; rubric self-score written |

---

## 6. Acceptance tests

Write the following as `accept.sh` (POSIX shell, run as `./accept.sh`), starting the server with defaults on port 8100 unless a test says otherwise.
Helper used throughout:

```sh
#!/bin/sh
BASE=http://127.0.0.1:8100
PASS=0; FAIL=0
ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); echo "FAIL $1"; }
check() { name=$1; shift; if "$@"; then ok "$name"; else bad "$name"; fi; }
status_line() { nc -w 2 127.0.0.1 8100 | head -n 1; }     # reads a raw response from stdin pipeline
metric() { curl -s $BASE/metrics | awk -v k="$1" '$1==k {print $2}'; }
```

**A1 health.** `test "$(curl -s -o /dev/null -w '%{http_code} %{size_download}' $BASE/healthz)" = "200 2"`

**A2 article (S2).**
```sh
curl -s -D /tmp/h1 -o /tmp/b1 $BASE/article/42; curl -s -o /tmp/b2 $BASE/article/42; curl -s -o /tmp/b3 $BASE/article/43
test "$(wc -c < /tmp/b1 | tr -d ' ')" = 20000 && cmp -s /tmp/b1 /tmp/b2 && ! cmp -s /tmp/b1 /tmp/b3 \
  && grep -qi '^etag: "a42"' /tmp/h1 && grep -qi '^cache-control: public, max-age=60, stale-while-revalidate=30' /tmp/h1 \
  && grep -qi '^content-type: text/html; charset=utf-8' /tmp/h1
```

**A3 errors and methods (S3).**
```sh
for p in 0 2000001 abc; do test "$(curl -s -o /dev/null -w '%{http_code}' $BASE/article/$p)" = 404 || echo "bad $p"; done
test "$(curl -s -o /dev/null -w '%{http_code}' -X POST $BASE/article/1)" = 405
curl -s -D - -o /dev/null -X POST $BASE/article/1 | grep -qi '^allow: GET, HEAD'
```

**A4 conditional (S4).** `test "$(curl -s -o /dev/null -w '%{http_code} %{size_download}' -H 'If-None-Match: "a42"' $BASE/article/42)" = "304 0"`

**A5 HEAD (S5).**
```sh
test "$(curl -sI $BASE/article/42 | tr -d '\r' | awk 'tolower($1)=="content-length:"{print $2}')" = 20000
test "$(curl -s -I -o /dev/null -w '%{size_download}' $BASE/article/42)" = 0
```

**A6 echo (S6).**
```sh
test "$(curl -s --data-binary 'hello' $BASE/echo)" = hello
test "$(printf 'chunky' | curl -s -H 'Transfer-Encoding: chunked' --data-binary @- $BASE/echo)" = chunky
printf 'POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 5000000\r\n\r\n' | nc -w 2 127.0.0.1 8100 | head -n 1 | grep -q ' 413 '
```

**A7 persistence (S7, S12).**
```sh
test "$(curl -s -o /dev/null -w '%{num_connects} ' $BASE/article/1 $BASE/article/2)" = "1 0 "
before=$(metric requests_reused_total); curl -s -o /dev/null $BASE/article/1 $BASE/article/2 $BASE/article/3
test "$(( $(metric requests_reused_total) - before ))" = 2
```
(`num_connects` is per transfer: 1 then 0 on a reused connection.)

**A8 close semantics (S7).**
```sh
curl -sI -H 'Connection: close' $BASE/healthz | tr -d '\r' | grep -qi '^connection: close'
test "$(curl -s --http1.0 -o /dev/null -w '%{http_code}' $BASE/healthz)" = 200
```

**A9 framing (S9).**
```sh
printf 'POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 4\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n' | nc -w 2 127.0.0.1 8100 | head -n 1 | grep -q ' 400 '
printf 'GARBAGE\r\n\r\n' | nc -w 2 127.0.0.1 8100 | head -n 1 | grep -q ' 400 '
printf 'GET /healthz HTTP/1.1\r\n\r\n' | nc -w 2 127.0.0.1 8100 | head -n 1 | grep -q ' 400 '
printf 'GET /healthz HTTP/2.0\r\nHost: x\r\n\r\n' | nc -w 2 127.0.0.1 8100 | head -n 1 | grep -q ' 505 '
printf 'GET /healthz HTTP/1.1\r\nHost: x\r\nX-Big: %s\r\n\r\n' "$(head -c 9000 /dev/zero | tr '\0' a)" | nc -w 2 127.0.0.1 8100 | head -n 1 | grep -q ' 431 '
```

**A10 pipelining (S10).**
```sh
printf 'GET /article/1 HTTP/1.1\r\nHost: x\r\n\r\nGET /article/2 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n' \
  | nc -w 2 127.0.0.1 8100 | tr -d '\r' | grep -iE '^(HTTP/1.1 |etag:)' | tr '\n' ' ' | grep -q 'HTTP/1.1 200 OK ETag: "a1" HTTP/1.1 200 OK ETag: "a2"'
```
(Adjust the exact reason phrase to your server's; keep the order check.)

**A11 idle timeout (S8).** Start a second server instance with `--port 8110 --idle-timeout-ms 1000`.
```sh
bash -c '
exec 3<>/dev/tcp/127.0.0.1/8110
sleep 2
printf "GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n" >&3 2>/dev/null
read -t 2 -r line <&3 && echo "BAD: got $line" || echo "OK: closed by server"
'
```
and check `idle_closed_total` increased by at least 1 on port 8110.

**A12 delay (S11).** With `--delay-ms 200`: `curl -s -o /dev/null -w '%{time_total}\n' $BASE/article/1` is between 0.2 and 0.3, and while 50 slow requests are in flight (`seq 50 | xargs -P50 -I{} curl -s -o /dev/null $BASE/article/{}`) a `curl $BASE/healthz` returns in under 50 ms.

**A13 max-conns (S13).** Start with `--max-conns 5`, hold 5 connections open (`for i in 1 2 3 4 5; do sleep 30 | nc 127.0.0.1 8100 & done`), then `curl -s -o /dev/null -w '%{http_code}' $BASE/healthz` returns 503 (or fails to connect, per your documented choice) and `/metrics` is reachable on a pre-existing connection or after the holders exit.

**A14 memory (S15).** Record `ps -o rss= -p $PID`, hold 1,000 idle connections (`sdm load http --url $BASE/article/1 --rps 2000 --concurrency 1200 --duration 20s --keepalive on` against a server started with `--delay-ms 500`, which keeps about 2,000 x 0.5 = 1,000 requests (and connections) in flight, or any holder you wrote), record again; difference must be below 102,400 KB.

**A15 graceful shutdown (S14).**
```sh
sdm load http --url $BASE --path-file paths-1m.txt --rps 500 --duration 6s --keepalive on --report json --out /tmp/sd.json &
LOAD=$!; sleep 2; kill -TERM $SERVER_PID; wait $LOAD
test "$(jq '.errors.reset + .errors.timeout' /tmp/sd.json)" = 0      # connect errors after exit are expected; resets are not
for i in 1 2 3 4 5; do kill -0 $SERVER_PID 2>/dev/null || break; sleep 1; done; ! kill -0 $SERVER_PID 2>/dev/null
```

**A16 counters (S12).** Fire exactly 10 requests (`seq 10 | xargs -I{} curl -s -o /dev/null $BASE/article/{}`) and check `requests_total` rose by exactly 10 and `status_2xx_total` by 10, then 3 requests to `/article/0` raise `status_4xx_total` by 3.

**A17 pool: reuse (P1, P2, SLO-6).**
```sh
./poolbench --target 127.0.0.1:8100 --paths paths-1m.txt --requests 20000 --concurrency 32 --pool-size 32 \
  --max-idle-age-ms 30000 --acquire-timeout-ms 1000 --out p1.json
jq -e '.ok == 20000 and .reuse_ratio >= 0.99 and .errors.reset == 0' p1.json
```

**A18 pool: idle race (P4, B3).** Server on 8110 with `--idle-timeout-ms 2000`.
```sh
for r in on off; do
  ./poolbench --target 127.0.0.1:8110 --paths paths-1m.txt --requests 400 --concurrency 4 --pool-size 4 \
    --max-idle-age-ms 5000 --think-ms 2500 --retry-stale $r --acquire-timeout-ms 1000 --out p2-$r.json
done
jq -e '.errors.reset == 0 and .stale_retries > 0' p2-on.json     # retry hides the race
jq -e '.errors.reset + .errors.other > 0' p2-off.json            # without it the race is visible
./poolbench --target 127.0.0.1:8110 --paths paths-1m.txt --requests 400 --concurrency 4 --pool-size 4 \
  --max-idle-age-ms 1500 --think-ms 2500 --retry-stale off --acquire-timeout-ms 1000 --out p2-fix.json
jq -e '.errors.reset == 0 and .stale_retries == 0' p2-fix.json   # idle expiry below the server timeout fixes it at the source
```
(400 requests at 4 workers x 2.5 s think time takes about 250 s; reduce `--requests` to 100 for a quick run: 25 requests per worker, 62 s.)

**A19 pool: bounded wait (P1).** Server with `--delay-ms 100`: `--pool-size 2 --concurrency 20 --acquire-timeout-ms 50` gives `acquire_timeouts > 0` and `pool_in_use_max == 2`; the same with `--pool-size 20` gives `acquire_timeouts == 0`.

**A20 pool: framing (P3).** Run `./poolbench` with `--requests 2000` against `sdm backend --port 8200` and against your server; both report `errors` all zero, `ok == 2000`, and the `sdm backend` run's server counters (`GET /__admin/stats`: `served`) equal 2000. A leaked or desynchronized connection shows up as `other` errors or timeouts.

Pass criterion: `accept.sh` prints `FAIL 0`. Run it from a clean checkout, twice.

---

## 7. Benchmark procedures (B1-B5)

Create `bench/REPORT.md` with these four tables, each preceded by a prediction paragraph.

**B1: reuse versus latency.** For L in 0, 25, 50, 100 (`POST /faults {"latency_ms": L}`), both servers, both `--keepalive` settings, run L-profile `sdm load http --url http://127.0.0.1:8101 --path-file paths-1m.txt --rps 500 --duration 30s --warmup 5s --timeout 3s --report json --out b1-$srv-$L-$ka.json`.
Columns: server, L, keepalive, p50, p99, achieved_rps, errors. Prediction: first compute `RTT_eff` from the L = 0 and L = 25 keep-alive-on runs; then predict the off/on difference under two hypotheses (the
proxy emulates the TCP handshake or does not) and say which one the data supports.

**B2: port exhaustion.** In a Linux container or VM running both your server and the load generator with `net.ipv4.ip_local_port_range=32768 33767`, run L2 at 30 rps with `--keepalive off` for 120 s. Report time to first
`errors.connect`, the success-rate cycle, and the long-run mean vs `1000/60 = 16.7/s`.

**B3: idle race.** A18 with five variants (retry on/off x max idle age 5,000/1,500 ms, plus think time 500 ms as the control); table of `errors`, `stale_retries`, `connections_opened`. Add the packet view: a `tcpdump` excerpt (in the server's namespace) showing a FIN followed by a request and a RST.

**B4: pool-size sweep.** Server `--delay-ms 25`; `./poolbench --concurrency 64 --requests 30000 --acquire-timeout-ms 5000 --pool-size P` for P in 1, 2, 4, 8, 16, 32, 64. Predict `throughput = min(P, 64) / (0.025 + overhead)` rps:
about 40, 80, 160, 320, 640, 1,280, 2,560 (up to your server's CPU ceiling; state where the curve flattens, and why). Plot or tabulate `acquire_wait_ms.p99`, which should fall from about `(64/P - 1) x 25 ms` (1,575 ms at P = 1; 25 ms at P = 32) to near 0 at P = 64.

**Analysis step (optional but expected).** Load all results into Postgres (`infra/compose/postgres.yml`) and produce the headline numbers by SQL:

```sql
CREATE TABLE bench_run (
  server        text    NOT NULL,
  latency_ms    integer NOT NULL,
  keepalive     boolean NOT NULL,
  achieved_rps  numeric NOT NULL,
  p50_ms        numeric NOT NULL,
  p99_ms        numeric NOT NULL,
  errors        integer NOT NULL DEFAULT 0,
  PRIMARY KEY (server, latency_ms, keepalive)
);
-- \copy bench_run FROM STDIN WITH (FORMAT csv, HEADER true)   (pipe b1.csv through psql)

SELECT server, latency_ms,
       max(p50_ms) FILTER (WHERE keepalive)                                         AS p50_on,
       max(p50_ms) FILTER (WHERE NOT keepalive)                                     AS p50_off,
       round(max(p50_ms) FILTER (WHERE NOT keepalive)
             - max(p50_ms) FILTER (WHERE keepalive), 2)                             AS handshake_penalty_ms
FROM bench_run
GROUP BY server, latency_ms
ORDER BY server, latency_ms;
```

---

## 8. Design document: what must be in it

Use `templates/design-doc.md` verbatim for headings. Specific questions your sections must answer (answers with numbers and tables, not prose):

1. **Estimation.** Page views per second average and peak; edge requests per second (HTML plus sub-resources); egress Gbps (cold/warm mix); origin HTML requests/s at hit ratios 95%, 98%, 99.5%; instances needed at your measured rps per instance and 60% target utilization.
   Show the arithmetic. A reference line: 20 M x 8 = 160 M views/day = 1,852 views/s average; a 5x breaking-news peak is 9,259 views/s.
2. **Why the edge.** Compute time to first byte for an APAC reader at 200 ms RTT to origin for a cold HTTPS connection (TLS 1.2 vs 1.3) versus a hit at a 20 ms PoP with a reused connection. State which parts are RTT-bound.
3. **Traffic steering.** GeoDNS vs anycast vs both: failure behaviour, resolver-location error, TTL choice, failover time = detection + TTL + client caching.
4. **Cache design.** Cache key and `Vary` rules (normalize `utm_*`, sort params, `Accept-Encoding` to three variants); TTLs for front page (seconds + `stale-while-revalidate`), articles (minutes + purge by surrogate key), versioned assets (1 year, immutable).
   Purge path and what happens if purge fails. Coalescing and shield, with the number of origin fetches per object per TTL with and without a shield for P PoPs.
5. **Live blog.** SSE vs WebSocket vs long polling, mapped to numbers: 50,000 connections, one update per 10-30 s, heartbeat interval below the smallest idle timeout on the path, per-connection memory, reconnect window for a full drop.
6. **Failure analysis.** The eight failures in D5, at least four with a command or experiment that exercises them (Lab 5, 6, 7, 9 recipes).
7. **Capacity plan.** First bottleneck as load grows (usually origin CPU, then shield egress, then PoP concurrency). Include prediction vs measured from this project's benchmarks.
8. **Rollout.** Steps, TTL pre-lowering schedule (for example: lower DNS TTL from 3600 s to 60 s at least 3600 s before step 1), canary percentages with hold times and abort metrics.

---

## 9. Stretch goals

1. **TLS.** Put nginx with a self-signed certificate in front of your server, measure `time_appconnect` with `curl -w`, and quantify the full vs resumed handshake cost at 0/25/50 ms injected latency.
2. **10,000 connections.** Hold 10,000 idle connections on your server; report memory per connection, file descriptor limits you had to raise, and the accept rate during a simultaneous reconnect.
3. **Coalescing proxy.** Write a tiny caching reverse proxy (any language) in front of your server with request coalescing and `stale-while-revalidate`; run Lab 7's stampede test against it and compare with nginx.
4. **Live endpoint.** Add `GET /live` as Server-Sent Events with a heartbeat comment every 15 s and `Last-Event-ID` resume; test with `curl -N`, then a reconnect storm using your own client with and without full jitter.
5. **Range requests** and `Accept-Encoding: gzip` with correct `Vary`.
6. **Two-tier edge.** Two nginx edges plus a shield nginx in Compose; measure origin fetches per object per TTL with and without the shield.
7. **HTTP/2.** Front the server with an HTTP/2-capable proxy; measure the effect of one lost segment (via `sdm proxy` `drop_rate`) on parallel requests versus HTTP/1.1 with 6 connections, and say what the proxy's fault model can and cannot show.

---

## 10. Deliverables

```
sdm-m01-project/
  server/            source and build/run instructions (one README.md, 10 lines or fewer)
  poolbench/         source and build/run instructions
  accept.sh          acceptance script from Section 6 (prints PASS/FAIL per test; exit status = number of failures, capped at 125)
  bench/
    REPORT.md        tables B1-B4 with predictions, commands, gaps explained
    raw/             all JSON outputs, tcpdump excerpts
    bench_run.csv    flat data for the SQL analysis
  design.md          design document, templates/design-doc.md headings
  SELF-SCORE.md      rubric self-assessment with evidence links
```

---

## 11. Grading rubric

Score each criterion at one of four levels; points are the weight times level / 4 (levels: 4 = exemplary, 3 = meets, 2 = partial, 1 = weak, 0 = missing). Pass is 70/100 with no criterion at 0.

| Criterion (weight) | 4 Exemplary | 3 Meets | 2 Partial | 1 Weak |
|---|---|---|---|---|
| Server correctness (15) | A1-A16 pass from a clean start, twice; plus extra tests for malformed edge cases the learner found | A1-A16 pass | 12-15 of 16 pass, failures explained | fewer than 12 pass, or passes only on a happy path |
| Server robustness and operations (10) | S13-S15 verified with measurements; graceful shutdown proven under load; memory per connection reported | S14 and S15 pass | one of S13-S15 fails or is unmeasured | no resource or shutdown handling |
| Pool client (15) | P1-P6 all pass; leak/desync tests included; behaves identically against `sdm backend`; documents the stale-retry safety argument | A17-A20 pass | pool works but A18 or A20 fails or frames incorrectly | no bounded wait, no framing, or reuse ratio under 0.9 |
| Benchmark method and analysis (20) | B1-B4 complete, written predictions made first, ratios and gaps explained quantitatively with RTT-count and Little's-law models, hypotheses on the proxy's fidelity tested, raw data committed | B1-B4 complete with predictions and mostly correct explanations | tables present but predictions after the fact, or gaps unexplained | numbers without commands or inputs |
| Estimation quality (10) | Every quantity derived with units; three hit-ratio scenarios; sensitivity analysis names the assumption that changes the design if 3x wrong; uses measured origin rps | Complete and correct arithmetic | arithmetic errors or missing assumptions | adjectives instead of numbers |
| Architecture and trade-offs (15) | Four or more real decisions with tables, numbers and "revisit if" conditions; correct use of keys, TTLs, shield, coalescing, steering; real ERD and diagrams | Three decisions, correct mechanisms | decisions asserted without alternatives, or one significant mechanism wrong | a CDN is declared to "solve" the problem |
| Failure analysis (10) | All eight failures with detection, blast radius, mitigation, and at least four exercised experimentally with evidence | All eight covered; two or more tested | five to seven covered, none tested | generic failure list |
| Communication and evidence (5) | Reviewer can reproduce every number from the commands given; diagrams render; no filler | Mostly reproducible | some numbers unsupported | cannot be followed |

Self-score in `SELF-SCORE.md` with a one-line evidence link per criterion. Then run the review checklist in `templates/review-checklist.md` against `design.md` and fix at least five findings.
