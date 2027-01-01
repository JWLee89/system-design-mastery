# Module 00 labs: measure your machine, then check the estimation toolkit against reality

Ten labs. They follow the day plan in `README.md` section 11 (Labs 1-3 on day 3, 4-5 on day 4, 6-7 on day 5, 8 on
day 6); labs 9 and 10 are extensions that make the tail-latency and cache-sizing arguments falsifiable. Every lab has a
falsifiable expectation and a "Break it" step. Budget 45-120 minutes per lab.

**All numbers below that depend on your CPU, disk, OS, Docker VM or kernel are flagged "hardware-dependent". The
shapes and ratios are the point; if your numbers differ, record yours and explain the difference.** Where a lab says
"predict first", write your prediction in your lab notes *before* running the measurement. A prediction made after the
fact teaches nothing.

## Common setup (do once)

```sh
cd /path/to/system-design-mastery
( cd tools && cargo build --release )          # produces tools/target/release/sdm
export PATH="$PWD/tools/target/release:$PATH"
export WORK="$HOME/sdm-work/m00"; mkdir -p "$WORK"
sdm --help >/dev/null && echo "sdm ok"
df -h "$WORK"                                   # know your free disk before generating big files
```

Conventions used in the labs:

* **Quick path** (about 1M rows or less than 2 minutes of load) is enough to pass the lab. **Full path** (20M-100M
  rows, 5-10 minute runs) gives tighter numbers and exposes behaviour that small data hides (cache effects, page
  cache eviction, bloat).
* Every generator or load command passes an explicit `--seed`. Re-running with the same seed must reproduce the same
  data byte for byte; Lab 4 verifies this.
* Wanted-but-missing capabilities are not invented here; they are listed under **Tool requests** at the end.
* `jq` is used for reading JSON reports in the examples. Any JSON-capable tool or language is fine; the labs never
  require a specific language. When a lab asks you to write a small program, it gives a CLI/file contract and
  acceptance checks; choose any language.
* Where a lab starts a long-running process, it tells you how to stop it. Always run the cleanup block.

---

## Lab 1: The memory hierarchy and syscall cost (build your own latency table, part 1)

**Goal.** Measure access latency as a function of working-set size and see the cache staircase; measure the cost of a
trivial syscall. Replace three rows of the "latency numbers" table with your own measurements.

**Prerequisites / setup.** No Docker. A compiler or interpreter for any language you like, built in its optimized
mode (a debug build of a pointer-chasing loop measures the debug build, not the memory). Close other heavy
applications. If on a laptop, plug in power and note that frequency scaling adds noise.

Write a program `memprobe` with this contract:

```text
memprobe --kib N [--steps 20000000]
  stdout: one line:   <N> <ns_per_load>      (floating point, 1 decimal)
  behaviour: allocate N KiB as an array of 8-byte indices forming ONE random cycle (so every index is visited
             exactly once per lap); then follow the chain `p = a[p]` for --steps steps, timing only the chase loop.
  exit 0.
```

and a program `syscallprobe`:

```text
syscallprobe [--iters 1000000]
  stdout: one line:  <ns_per_call>
  behaviour: call one trivial syscall that cannot be served from a user-space cache (for example write 1 byte to
             /dev/null, or getppid via the raw syscall interface) --iters times; report total_time / iters.
```

**Acceptance checks (run these before trusting your numbers).**

```sh
memprobe --kib 16   | awk '{ if ($2 > 0 && $2 < 50) print "plausible"; else print "SUSPECT" }'
memprobe --kib 16 --steps 1000000 | wc -l          # prints 1
for k in 16 256 4096 65536 524288; do memprobe --kib $k; done | tee "$WORK/mem.txt"
```

A result of 0.0 ns means the optimizer deleted your loop (consume the final index, e.g. print it to stderr or pass it
to an opaque function). The chain must be one random cycle: if you used a plain random permutation, the chase can fall
into a short cycle that fits in L1 and every size looks fast.

**Tasks.**

1. Find your cache sizes without looking them up from the data sheet:
   macOS `sysctl hw.l1dcachesize hw.l2cachesize hw.l3cachesize`, Linux `lscpu | grep -i cache`. Write them down.
2. **Predict first:** for each of 16 KiB, 256 KiB, 4 MiB, 64 MiB, 512 MiB write your expected ns/load.
3. Run `memprobe` for working sets 16 KiB, 64 KiB, 256 KiB, 1 MiB, 4 MiB, 16 MiB, 64 MiB, 256 MiB, 512 MiB. Repeat each
   three times and keep the median.
4. Run `syscallprobe` five times; keep the median and the spread.
5. Plot (or table) ns/load versus working-set size on a log x-axis. Mark your cache sizes on it.
6. Compute the ratio DRAM latency / L1 latency, and the ratio between your DRAM number and the "network round trip in
   the same AZ" row (100-500 us) of the lesson's table.

**What to measure.** `ns_per_load` at each size; `ns_per_syscall`; the ratio `dram_over_l1`; the working-set size at
which the first step up occurs for each level.

**Expected observations (hardware-dependent).**

| Working set | Expected ns/load (typical laptop/server, 2020s) |
|---|---|
| 16 KiB (fits L1) | 1-2 ns |
| 256 KiB (L2) | 3-6 ns |
| 4 MiB (L2/L3 boundary) | 5-15 ns |
| 64 MiB (L3 miss on most CPUs) | 80-150 ns |
| 512 MiB (DRAM + TLB misses) | 100-200 ns |

The shape is a staircase with steps near your cache sizes and a roughly 50-150x jump from L1 to DRAM. Apple-silicon
parts have very large L2 caches (several MiB to tens of MiB per cluster), so the L2-to-DRAM step appears later than
on x86; that is a prediction you can check against step 1. A trivial syscall costs roughly 50-500 ns (more on systems
with heavier kernel mitigations, and more again inside a VM).

**Break it.** (a) Replace the random cycle with a sequential walk (`a[i] = i + 1` modulo N) and rerun at 512 MiB. The
prefetcher hides latency and ns/load collapses to roughly the L2 level or below: you have just measured why layout
and access order matter more than size. (b) Run the 64 MiB probe while a second copy of the same probe runs at 512 MiB
in another terminal; observe the interference (shared L3 and memory bandwidth).

**Reflection.**

1. Which step is the biggest, and what does it say about when a cache in front of a database is worth its complexity?
2. Your DRAM number versus a same-AZ network hop: how many DRAM accesses fit in one network round trip? What does
   that imply about a design that makes ten sequential service calls per request?
3. If the chase loop were allowed to run two independent chains at once, what would happen to ns/load per access
   and why? (Memory-level parallelism: latency stays, throughput doubles.)
4. Which of your numbers will you reuse in the project's latency budget, and with what range?

**Cleanup.** Delete `$WORK/mem.txt` if you do not need it. Nothing is running.

---

## Lab 2: Durability costs an fsync (build your own latency table, part 2)

**Goal.** Measure the gap between a write that lands in the page cache and a write forced to stable storage, then
show that the same gap bounds PostgreSQL's commit rate.

**Data volume.** Part A writes 2,000-20,000 records of 4 KiB (8-80 MB). Part B inserts single rows for 20-30 s per
setting (tens of thousands of rows).

**Prerequisites / setup.**

```sh
docker compose -f infra/compose/postgres.yml up -d
docker compose -f infra/compose/postgres.yml exec postgres pg_isready -U app -d app
psqlx() { docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }
```

**Part A: write a probe.** Any language. Contract:

```text
fsyncprobe --path FILE [--size 4096] [--count 2000] --mode none|fdatasync|fsync
  stdout: one latency in MICROSECONDS per line, one line per record, for the call under test:
            mode none      -> the append (write) call only
            mode fdatasync -> the data-sync call that follows each append (append itself not counted)
            mode fsync     -> the full file sync that follows each append (append itself not counted)
  behaviour: open FILE (create/truncate), append --size bytes --count times; in modes other than none, sync after
             every append. Delete FILE on exit.
```

On macOS, a plain `fsync` does not flush the drive's volatile cache; the system call `fcntl(F_FULLFSYNC)` does and is far
slower. Make `fsync` mode use the strongest flush your OS offers, and say in your notes which one you used. (This is
exactly the distinction between PostgreSQL's `wal_sync_method` choices.)

Acceptance checks:

```sh
fsyncprobe --path "$WORK/p.tmp" --count 2000 --mode none      | wc -l          # 2000
fsyncprobe --path "$WORK/p.tmp" --count 2000 --mode fdatasync | sdm util histogram -
fsyncprobe --path "$WORK/p.tmp" --count 2000 --mode none      | sdm util histogram -
ls "$WORK/p.tmp" 2>/dev/null || echo "cleaned up"                            # cleaned up
```

**Part B: the same gap inside a database.**

```sh
psqlx -c "DROP TABLE IF EXISTS commit_probe; CREATE TABLE commit_probe (id bigserial PRIMARY KEY, v int NOT NULL);"
docker compose -f infra/compose/postgres.yml exec -T postgres sh -c "cat > /tmp/commit.sql" <<'EOF'
INSERT INTO commit_probe (v) VALUES (1);
EOF
psqlx -c "SHOW synchronous_commit;" -c "SHOW fsync;" -c "SHOW wal_sync_method;"
# one client, one commit per statement (autocommit), 20 seconds:
docker compose -f infra/compose/postgres.yml exec -T postgres pgbench -n -c 1 -j 1 -T 20 -f /tmp/commit.sql -U app app
```

**Tasks.**

1. **Predict first:** write your guess for the p50 of `none` and of `fdatasync` on your disk, and for single-client
   commits per second in Part B.
2. Run Part A in the three modes at `--count 2000`, from a directory on your normal filesystem. Record p50 and p99
   with `sdm util histogram`.
3. Run Part A again with the file on a bind-mounted Docker volume or any network/USB path you have, if you have one;
   otherwise skip.
4. Run Part B with `synchronous_commit = on` (default): record `tps` and the reported latency average.
5. Set `synchronous_commit = off` and rerun:
   ```sh
   psqlx -c "ALTER SYSTEM SET synchronous_commit = off;" -c "SELECT pg_reload_conf();"
   docker compose -f infra/compose/postgres.yml exec -T postgres pgbench -n -c 1 -j 1 -T 20 -f /tmp/commit.sql -U app app
   ```
6. With `synchronous_commit = on` again (`ALTER SYSTEM RESET synchronous_commit;` then reload), run with 16 clients:
   `pgbench -n -c 16 -j 4 -T 20 -f /tmp/commit.sql -U app app`. Observe the group-commit effect.
7. Compute, for each result, the implied "commits per fsync" = tps x (fdatasync p50 in seconds).

**What to measure.** `write_p50_us`, `write_p99_us`, `sync_p50_us`, `sync_p99_us`, `sync_over_write_ratio`;
pgbench `tps` with 1 client sync on, 1 client sync off, 16 clients sync on; derived `commits_per_fsync`.

**Expected observations (hardware-dependent).**

* Append into page cache: 3-50 us p50. Forced sync: 50 us to 3 ms p50 on SSDs with power-loss protection or fast
  NVMe; 1-10 ms on consumer SSDs and on macOS with full flush. The ratio is typically 10-100x.
* Part B, 1 client, sync on: approximately `1 / (sync_p50 + ~0.3 ms)` transactions per second, so 300-3,000 tps. Docker
  Desktop on a laptop adds a VM layer: expect a different (often higher or noisier) sync cost than Part A measured
  natively. That difference is itself a finding.
* Sync off: several times higher (often 3-20x) because commits no longer wait for the device. The WAL writer still
  flushes in the background, so the risk window is bounded (documented in PostgreSQL's WAL configuration chapter) but
  a crash can lose recently acknowledged commits.
* 16 clients, sync on: tps rises well above the 1-client figure (often 5-12x) while per-commit latency rises only
  modestly: many commits share one flush. `commits_per_fsync` grows from about 1 toward 10+.

**Break it.** Make the durability gap lethal, then observe what you lost. With `synchronous_commit = off`:

```sh
psqlx -c "ALTER SYSTEM SET synchronous_commit = off;" -c "SELECT pg_reload_conf();"
psqlx -c "TRUNCATE commit_probe;"
docker compose -f infra/compose/postgres.yml exec -T postgres pgbench -n -c 4 -j 2 -T 5 -f /tmp/commit.sql -U app app
docker kill -s KILL sdm-postgres          # immediate process kill of the container, not a clean shutdown
docker compose -f infra/compose/postgres.yml up -d
until docker compose -f infra/compose/postgres.yml exec -T postgres pg_isready -U app -d app; do sleep 1; done
psqlx -c "SELECT count(*) FROM commit_probe;"
```

Compare the row count after recovery with the number of transactions pgbench reported as completed. A kill of the
container is a process crash, not a power cut, and the OS page cache survives it, so you may lose nothing or only a
small tail; the point is that the setting permits loss and that the loss window is bounded by roughly
`3 x wal_writer_delay` (default `wal_writer_delay` is 200 ms). Repeat with `synchronous_commit = on` (reset first) and
confirm every acknowledged commit survives. Note honestly in your report what a real power failure would add.

**Reflection.**

1. Why does a database that fsyncs every commit top out at a few hundred to a few thousand commits per second per
   device, and why does adding clients help?
2. Which workloads in this curriculum can tolerate `synchronous_commit = off` (clickstream, page-view counters) and
   which cannot (payments)? State the RPO you would write in the NFR table for each.
3. How does your Docker-versus-native measurement change the number you would put in a capacity plan?

**Cleanup.**

```sh
psqlx -c "ALTER SYSTEM RESET synchronous_commit;" -c "SELECT pg_reload_conf();" -c "DROP TABLE IF EXISTS commit_probe;"
docker compose -f infra/compose/postgres.yml down -v
rm -f "$WORK/p.tmp"
```

---

## Lab 3: Round-trip time, loopback versus injected latency versus reality

**Goal.** Establish what a network hop costs on your machine, and verify that you can inject a known latency with
`sdm proxy` and recover it from client-side measurements. Then see timeouts and connection setup appear as failure modes.

**Data volume.** Light: 20-30 s runs at 200 rps (4,000-6,000 requests each).

**Setup.**

```sh
sdm backend --port 9001 --name lab3 &  echo $! > "$WORK/backend.pid"
sdm util wait-http http://127.0.0.1:9001/health --timeout 30s
sdm proxy --listen :9201 --upstream 127.0.0.1:9001 --admin :9202 &  echo $! > "$WORK/proxy.pid"
sleep 1; curl -s http://127.0.0.1:9202/faults ; echo
curl -s http://127.0.0.1:9201/ ; echo            # {"name":"lab3",...} proves the proxy path works
```

**Tasks.**

1. **Predict first:** p50 of an HTTP request to the local backend; p50 when the proxy adds 20 ms of latency.
2. Baseline, direct to the backend (loopback):
   ```sh
   sdm load http --url http://127.0.0.1:9001/ --rps 200 --duration 30s --warmup 5s --report json --out "$WORK/direct.jsonl" > "$WORK/direct.json"
   jq '.latency_ms, .achieved_rps, .errors' "$WORK/direct.json"
   ```
3. Through the proxy with no faults (`GET /faults` must show empty/default state). Record the p50 delta: the proxy's own cost.
4. Inject latency and measure:
   ```sh
   for L in 5 20 50; do
     curl -s -X POST http://127.0.0.1:9202/faults -d "{\"latency_ms\": $L}" >/dev/null
     sdm load http --url http://127.0.0.1:9201/ --rps 200 --duration 30s --warmup 5s --report json > "$WORK/proxy_$L.json"
     echo "latency_ms=$L"; jq -c '.latency_ms' "$WORK/proxy_$L.json"
   done
   ```
   Establish whether the injected latency is added once or twice per request (once per direction), by regression:
   slope of measured p50 versus `L`.
5. Add jitter: `{"latency_ms": 20, "jitter_ms": 15}` and compare p50 and p99 with the no-jitter run.
6. Connection setup: repeat the `L=20` run with `--keepalive off` and compare p50 with `--keepalive on`. Explain any
   difference in terms of round trips (TCP handshake, per-connection costs in the proxy).
7. Real network (optional but recommended): `ping -c 20 <a host in your region>` and
   `curl -o /dev/null -s -w 'dns=%{time_namelookup} connect=%{time_connect} tls=%{time_appconnect} ttfb=%{time_starttransfer}\n' https://<some site>`.
   Compute RTT multiples: `connect` is about 1 RTT, `tls - connect` about 1 RTT for TLS 1.3 (2 for 1.2).
8. Fill the latency-table rows "loopback RTT", "injected RTT", "same-region RTT" with your measurements.

**What to measure.** `p50, p90, p99` per condition; `delta_p50 = p50(L) - p50(0)`; `slope = d(p50)/dL`; connect and
TLS times from `curl -w`.

**Expected observations (hardware-dependent).**

* Direct loopback p50: 0.1-1 ms (it measures the stack and the backend, not a wire).
* Proxy with no fault: adds roughly 0.05-0.5 ms.
* Delta p50 versus injected `L`: linear with slope between 1 and 2 (1 if the proxy delays only the request direction
  or the first chunk per exchange, 2 if it delays both directions). Whichever you measure, it is a property of the
  fault injector and you must account for it in later labs. The linearity is the falsifiable part: R^2 above 0.99.
* Jitter raises p99 by about `jitter_ms` without moving p50 much (the exact shape depends on the proxy's jitter
  distribution; report what you see).
* `--keepalive off` adds roughly one extra loopback connect per request (sub-millisecond on loopback), so on loopback
  the difference is small; the lesson is that with a 50 ms WAN RTT the same effect is +50 ms and +100 ms with TLS.

**Break it.**

```sh
curl -s -X POST http://127.0.0.1:9202/faults -d '{"latency_ms": 0, "blackhole": true}'
sdm load http --url http://127.0.0.1:9201/ --rps 50 --duration 20s --timeout 2s --warmup 0s --report json | jq '{sent, completed, errors, dropped_client, p99: .latency_ms.p99}'
curl -s -X DELETE http://127.0.0.1:9202/faults
curl -s -X POST http://127.0.0.1:9202/faults -d '{"drop_rate": 0.1}'
sdm load http --url http://127.0.0.1:9201/ --rps 100 --duration 20s --timeout 2s --warmup 0s --report json | jq '{sent, completed, ok_2xx, errors}'
curl -s -X DELETE http://127.0.0.1:9202/faults
```

Blackhole: every request must end as a `timeout` error at about 2 s; no response arrives. Because the generator is open
loop it keeps scheduling 50 rps, so in-flight requests pile up to about `50 x 2 = 100` (Little's law) and, if you
lower `--concurrency` to 20, `dropped_client` becomes non-zero. Verify both. Drop rate 0.1 should produce roughly 10%
failures (`reset` or `other` errors; the exact fraction depends on how the proxy applies the drop per connection versus
per request, so report what you measure, and note that with keepalive on, a dropped connection fails more than one
request).

**Reflection.**

1. Your measured loopback RTT is the floor for any same-host design. How much of a 200 ms p99 budget does a cold HTTPS
   request from a client 80 ms away consume before the first byte? (Compute 3 x 80 ms.)
2. Why do blackholes cause more damage than refusals (`refuse`) for a caller with no timeout?
3. What did the open-loop generator show during the blackhole that a closed-loop client would have hidden?

**Cleanup.**

```sh
kill "$(cat "$WORK/proxy.pid")" "$(cat "$WORK/backend.pid")"; rm -f "$WORK"/*.pid
```

---

## Lab 4: Generator throughput, bytes per row, and determinism (data-volume calibration)

**Goal.** Learn how fast you can create data and how big it is in each format, verify that `--seed` makes data
reproducible, and extrapolate 1M-row measurements to 100M rows. This calibrates every later "generate N rows" step.

**Data volume.** Quick path: 1M rows (about 100 MB of CSV). Full path: 10M rows to disk and 100M rows streamed to
`wc -c` (about 10 GB flowing through a pipe, nothing stored). Check `df -h "$WORK"` first; you need about 1.5 GB free for
the 10M-row file.

**Setup.** Common setup only.

**Tasks.**

1. **Predict first:** bytes per users row in CSV and rows per second to `/dev/null`.
2. Throughput to `/dev/null`, so neither disk nor pipe limits the generator:
   ```sh
   time sdm gen users --count 1m --seed 42 --format csv --out /dev/null
   time sdm gen users --count 10m --seed 42 --format csv --out /dev/null
   ```
   rows/s = count / real time. Do the same for `orders`, `events`, `urls`, `keys`: for each use `--count 1m --seed 42`.
   (`gen orders` needs `--users`; use `--users 1m`. `gen keys` needs `--keyspace`; use `--keyspace 1m`.)
3. Bytes per row in each format for users at 1M rows (pipe through `wc -c`; `--header` adds one line, negligible):
   ```sh
   for f in csv tsv ndjson sql; do
     if [ "$f" = sql ]; then extra="--table users"; else extra=""; fi
     printf "%s " $f; sdm gen users --count 1m --seed 42 --format $f $extra --out - | wc -c
   done
   ```
4. Linearity: stream sizes for 1M, 10M and 100M rows (the 100M run streams; no disk used) and compute bytes/row each time:
   ```sh
   for n in 1m 10m 100m; do printf "%s " $n; sdm gen users --count $n --seed 42 --format csv --out - | wc -c; done
   ```
   Quick path: 1M and 10M only. Bytes per row must stay nearly constant (slight growth as ids gain digits).
5. Compression: `sdm gen users --count 1m --seed 42 --out - | gzip -1 | wc -c`. Compute the ratio versus raw.
6. Determinism and checksum:
   ```sh
   sdm gen users --count 1m --seed 42 --out "$WORK/u_a.csv"
   sdm gen users --count 1m --seed 42 --out "$WORK/u_b.csv"
   cmp "$WORK/u_a.csv" "$WORK/u_b.csv" && echo identical
   sdm util checksum "$WORK/u_a.csv"; sdm util checksum "$WORK/u_b.csv"
   sdm gen users --count 1m --seed 43 --out "$WORK/u_c.csv"; sdm util checksum "$WORK/u_c.csv"
   ```
7. Skew is real: look at the shape of the data you will later reason about.
   ```sh
   sdm gen users --count 1m --seed 42 --header --out - | cut -d, -f4 | tail -n +2 | sort | uniq -c | sort -rn | head -8
   sdm gen users --count 1m --seed 42 --header --out - | cut -d, -f5 | tail -n +2 | sort | uniq -c | sort -rn
   ```
   (CSV column 4 is `country`, column 5 is `plan`; this works because users fields contain no commas. If a field ever
   contains a quoted comma, use a CSV-aware tool.)

**What to measure.** `rows_per_sec` and `MB_per_sec` per generator; `bytes_per_row` per format; `gzip_ratio`; checksum
equality; top-8 country shares; plan shares.

**Expected observations (hardware-dependent).**

* A single-threaded streaming generator to `/dev/null`: roughly 0.3-5 million rows/s for users (90-600 MB/s).
  Piping to `wc -c` is slower than `/dev/null` by 10-50% because of the pipe. Writing to a spinning disk or a slow
  filesystem is slower still: that is the first lesson in "what is my bottleneck".
* CSV users row: 90-130 bytes. NDJSON is 40-80% larger than CSV (field names repeated); SQL `INSERT` text is
  15-40% larger than CSV; TSV is within a few percent of CSV.
* Bytes per row at 1M, 10M and 100M rows: equal within 5%. 100M rows is about 9-13 GB of CSV, so storing it needs
  planning: this is why generators stream.
* gzip -1 ratio: 2-4x on this kind of text (the data is partly random; real data compresses differently).
* Same seed gives identical files and identical checksums; a different seed gives a different checksum.
* Country: a few countries dominate (Zipf 1.1 default skew: the top country holds roughly 18-30% of rows, the top
  8 together 50-70%, depending on the size of the country table; verify). Plan: close to 90% `free`, 9% `pro`, 1% `enterprise`.

**Break it.** Corrupt one byte and watch the checksum catch it; then change the order of rows and watch the
order-independent checksum *not* change:

```sh
cp "$WORK/u_a.csv" "$WORK/u_bad.csv"
printf 'X' | dd of="$WORK/u_bad.csv" bs=1 seek=5000000 count=1 conv=notrunc 2>/dev/null
sdm util checksum "$WORK/u_bad.csv"          # must differ from u_a
( head -1 "$WORK/u_a.csv"; tail -n +2 "$WORK/u_a.csv" | sort ) > "$WORK/u_sorted.csv"
sdm util checksum "$WORK/u_sorted.csv"       # equals u_a if the checksum is order independent and the header is hashed the same way
```

If the sorted file's checksum differs because the header row is treated as data, repeat with `--no-header` files and
explain. Then inject overload: run three generators at once (`&`) and see the per-process rate fall as cores and
memory bandwidth are shared.

**Reflection.**

1. If a design doc says "100M users, 1 KB per row", what does your measured CSV size per row tell you about how
   wrong that might be before you add indexes and replication?
2. Why is an order-independent checksum the right tool for verifying a migration or a replica?
3. What data-skew facts from step 7 will change a sharding decision later (module on partitioning)?

**Cleanup.** `rm -f "$WORK"/u_*.csv`.

---

## Lab 5: Utilization and the hockey stick (live backend versus simulator versus M/M/1)

**Goal.** Reproduce W = 1/(mu - lambda) on a real HTTP server, overlay it with `sdm sim queue`, and measure how p99
diverges from the mean as utilization rises.

**Data volume.** No data; 60-180 s per load level. Full path uses 180 s runs and also an M/M/4 comparison.

**Setup.** A backend that behaves as an M/M/1 server: one worker (`max_concurrent = 1`), exponential service time with
a 10 ms mean (so mu = 100/s), and a deep wait queue so overflow does not interfere:

```sh
sdm backend --port 9001 --name mm1 &  echo $! > "$WORK/backend.pid"
sdm util wait-http http://127.0.0.1:9001/health --timeout 30s
curl -s -X POST http://127.0.0.1:9001/__admin/config \
  -d '{"latency_ms": {"dist": "exp", "mean": 10}, "max_concurrent": 1, "queue_len": 2000}'
curl -s http://127.0.0.1:9001/__admin/stats
```

**Theory to compute first (write the table before measuring).** With mu = 100/s, S = 10 ms:

| rho | lambda (rps) | W = S/(1-rho) | p99 sojourn = ln(100) x W |
|---|---|---|---|
| 0.3 | 30 | 14.3 ms | 65.8 ms |
| 0.6 | 60 | 25.0 ms | 115.1 ms |
| 0.8 | 80 | 50.0 ms | 230.3 ms |
| 0.95 | 95 | 200 ms | 921 ms |

**Tasks.**

1. Check capacity: `sdm load http --url http://127.0.0.1:9001/ --rps 20 --duration 20s --warmup 3s --report json | jq .latency_ms`.
   Mean should be near 10 ms/(1-0.2) = 12.5 ms plus about 0.2 ms of HTTP overhead.
2. For each lambda in 30, 60, 80, 95:
   ```sh
   sdm load http --url http://127.0.0.1:9001/ --rps 80 --duration 180s --warmup 20s --timeout 10s \
     --concurrency 512 --report json --out "$WORK/mm1_80.jsonl" > "$WORK/mm1_80.json"
   jq -c '{achieved_rps, ok_2xx, dropped_client, latency_ms}' "$WORK/mm1_80.json"
   ```
   Use `--timeout 10s` (the default 2 s would count the 95% tail as errors) and a large `--concurrency` (otherwise
   `dropped_client` would cap the queue, see Break it).
3. Simulate the same four points and compare the sojourn mean and p99:
   ```sh
   sdm sim queue --arrival-rate 80 --service-rate 100 --servers 1 --service-dist exp --duration 600s
   ```
   Note which output line to compare: the simulator prints wait and sojourn separately; the load generator measures
   sojourn (queue + service).
4. Put the four results in one table: measured mean, measured p99, simulated mean, simulated p99, theory mean, theory p99.
5. Little's law check at lambda = 80: while the run is in progress, sample
   `curl -s http://127.0.0.1:9001/__admin/stats` a few times and read `in_flight + queue_depth`; compare with
   `lambda x W = 80 x 0.050 = 4.0`.
6. Variance matters: reconfigure to `"dist": "const", "mean": 10` and run lambda = 80 again. The Pollaczek-Khinchine
   result predicts the mean queue wait is halved relative to exponential service (Cs = 0 versus 1): theory mean
   sojourn = 10 + 0.5 x 40 = 30 ms. Compare with the 50 ms of the exponential case. Also compute the simulator's
   value with `--service-dist const`.
7. Pooling: run the simulator with four servers at the same utilization and compare p99:
   `sdm sim queue --arrival-rate 320 --service-rate 100 --servers 4 --service-dist exp --duration 600s`. Report how much
   lower the wait is than in the 1-server rho = 0.8 case.

**What to measure.** Mean and p99 latency per `rho`; `achieved_rps` (must equal the target within 2% if the system is
stable); `dropped_client` (must be 0); the p99/mean ratio.

**Expected observations (hardware-dependent offset, shape is not).**

* Measured values follow the theory table within a factor of 1.3 at rho <= 0.8, plus a constant 0.2-1 ms of HTTP
  and scheduling overhead. At rho = 0.95 the measurement is noisy (a 180 s run contains only about 17,000 requests
  and the queue is slow to reach steady state): expect mean 120-300 ms and p99 600-1,300 ms, and different seeds or
  runs to differ by 30% or more. That noise is itself the lesson.
* p99/mean is about 4.6 for the exponential case at every rho (the sojourn time is exponential), and lower
  (roughly 2-3x) in the constant-service case at the same rho because the tail is shorter.
* Constant-service mean at rho = 0.8: near 30-32 ms, versus about 50-52 ms for exponential.
* Simulator vs live backend: within 10% of each other on mean at rho <= 0.8 (simulator exact to its own sampling error).
* Four servers at rho = 0.8 (M/M/4, Erlang C): mean wait is about 7.5 ms versus 40 ms for one server at the same utilization (mean sojourn about 17.5 ms versus 50 ms); p99 falls similarly.

**Break it.** Overload and watch the queue turn into a latency ramp, then into errors.

```sh
# ramp through saturation: rho = 0.2 -> 1.2 over 120 s (rho = 1 at 96 s)
sdm load http --url http://127.0.0.1:9001/ --rps-profile "0s:20,120s:120" --duration 120s --timeout 10s \
  --concurrency 512 --interval 5s --report text
```

Watch the per-interval p50 and p99: flat and small below rho of about 0.7, steeply rising from 0.9, and unbounded
growth past rho = 1 (a queue that grows by about `lambda - mu` requests per second). Then bound the queue and see
admission control:

```sh
curl -s -X POST http://127.0.0.1:9001/__admin/config -d '{"queue_len": 20}'
sdm load http --url http://127.0.0.1:9001/ --rps 150 --duration 30s --warmup 5s --report json | jq '{status_counts, dropped_client, latency_ms}'
```

At 150 rps offered against 100/s capacity, about one third of the requests should be answered `503` quickly, while the
rest see latency bounded by roughly `(queue_len + 1) x S` (about 0.2 s). Lastly, cap the client: with
`--concurrency 8` at 80 rps against the M/M/1 backend (restore `queue_len` to 2000 first), requests are dropped by the client
whenever 8 are already in flight. That is an M/M/1/8 system, whose blocking probability at rho = 0.8 is
`(1-rho) rho^8 / (1-rho^9)` = 3.9%; expect `dropped_client` near 4% of scheduled requests. Little's law also says
the cap bounds throughput at `8 / W` requests/s: verify the arithmetic for your measured W.

**Reflection.**

1. Why does an autoscaler that triggers at 85% CPU react too late, in light of your measured p99 at 0.8 versus 0.95?
2. Which change reduced latency more at equal utilization: lower service-time variance or pooling four servers? What
   does that say about where to invest?
3. A bounded queue returns errors quickly instead of latency slowly. When is that the right trade, and what must clients do?

**Cleanup.** `kill "$(cat "$WORK/backend.pid")"; rm -f "$WORK"/mm1_*.json* "$WORK/backend.pid"`.

---

## Lab 6: Estimating storage, then measuring bytes per row with real generated data

**Goal.** Build a storage estimate for a users table from first principles, then measure the real text size and the
effect of format, compression and key skew. This is the pencil half of Lab 7.

**Data volume.** Quick path: 1M rows. Full path: 20M rows to disk (about 2.2 GB of CSV) and 100M streamed.

**Setup.** Common setup only.

**Tasks.**

1. **Estimate on paper first** the average CSV bytes per row of the `users` schema
   (`id,username,email,country,plan,created_at,last_login_at,is_active`), given: id up to 8 digits; assume usernames about
   10 characters; emails about 25 characters; country 2; plan averaging 4.2 characters (90% `free`, 9% `pro`, 1%
   `enterprise`: compute the weighted mean: 0.9 x 4 + 0.09 x 3 + 0.01 x 10 = 3.97); timestamps `2024-05-17T08:12:44Z`
   are 20 characters; boolean 4-5 characters; plus 7 commas and a newline. Sum it, state the range.
2. Measure: `sdm gen users --count 1m --seed 42 --out - | wc -c` and divide by 1,000,000. Compare with your estimate. List
   which assumption was wrong and by how much.
3. Compute what 100M rows cost in CSV, NDJSON and SQL from Lab 4's per-format sizes, and in gzip. Write the numbers as a
   mini table with units (GB).
4. Per-column size breakdown: use `cut` to measure each column's total bytes:
   ```sh
   sdm gen users --count 1m --seed 42 --header --out "$WORK/u.csv"
   for c in 1 2 3 4 5 6 7 8; do printf "col %s: " $c; tail -n +2 "$WORK/u.csv" | cut -d, -f$c | wc -c; done
   ```
   (Each count includes one newline per row; subtract 1,000,000 to get field bytes. Your estimate should be a sum of these.)
5. A second table, `orders`, with the same method: `sdm gen orders --count 1m --users 100000 --seed 42 --out - | wc -c`,
   then estimate the size of 10 orders per user per year for 5 years of 5M active users, including a x3 replication factor and 1.5x index
   and slack overhead: show every multiplication.
6. Heavy-buyer skew (the reason averages lie): with `--user-skew zipf:1.1`, count orders per user at 1M orders, 100,000 users:
   ```sh
   sdm gen orders --count 1m --users 100000 --user-skew zipf:1.1 --seed 42 --out - | cut -d, -f2 | sort | uniq -c | sort -rn | head -5
   sdm gen orders --count 1m --users 100000 --user-skew uniform --seed 42 --out - | cut -d, -f2 | sort | uniq -c | sort -rn | head -5
   ```
   Compare the heaviest user under skew with the mean of 10 orders/user (and with the uniform case).

**What to measure.** `csv_bytes_per_row`, per-column bytes, `ndjson_over_csv`, `gzip_ratio`, estimation error
(`|est - measured| / measured`), top-user order counts under skew and under uniform.

**Expected observations (hardware-dependent only for timings; sizes are properties of the generator).**

* A careful paper estimate lands within 15-25% of the measured CSV bytes per row. A casual "100 bytes" estimate
  also lands within 30% here; the exercise is learning *which* column dominates (the emails and the two timestamps
  typically account for more than half of the bytes).
* 100M rows of users: roughly 9-13 GB CSV, 14-20 GB NDJSON, 3-5 GB gzipped CSV (ranges only; use your numbers).
* Under `zipf:1.1` the heaviest user holds a very large share (for a pure Zipf with s = 1.1 over 100,000 users the top rank
  gets 1 / H = 13.5% of all orders, about 135,000 of 1M; the generator's exact skew construction may differ, so report yours), versus about 10 +/- 3 for the uniform case with a maximum
  around 30. Averages (10 per user) predict neither.

**Break it.** Show how a single wrong unit wrecks the plan. Recompute step 5 once with KB = 1,000 and once with
KiB = 1,024 and TB versus TiB; then once more mistaking "bytes per row" for "bits per row". Report the three errors as
percentages (KB versus KiB: 2.4%; TB versus TiB: 10%; bits versus bytes: 8x). Add the unit to every line of your estimate to
make these impossible.

**Reflection.**

1. Which assumption in your estimate had the biggest uncertainty, and how would you reduce it for a *new* product with no data yet?
2. How would the answer change if you stored `country` and `plan` as small integers? When is that not worth the complexity?
3. If the heaviest user has 50,000 orders, what API design decision does that force (pagination, caps)?

**Cleanup.** `rm -f "$WORK"/u.csv "$WORK"/u_*.csv`.

---

## Lab 7: Estimate versus PostgreSQL: heap, indexes, bloat

**Goal.** Predict the on-disk size of a table and its indexes, load generated data into PostgreSQL 16, compare, and
observe MVCC bloat.

**Data volume.** Quick path: 1M rows (heap about 100-130 MB). Full path: 20M rows (about 2-2.6 GB heap, about 1.5 GB of
indexes, load time minutes). Do **not** load 100M rows on a laptop Docker VM unless you have 40+ GB of free disk.

**Setup.**

```sh
docker compose -f infra/compose/postgres.yml up -d
until docker compose -f infra/compose/postgres.yml exec -T postgres pg_isready -U app -d app; do sleep 1; done
psqlx() { docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }
sdm gen users --count 1m --seed 42 --header --out "$WORK/users_1m.csv"      # quick path
# full path: sdm gen users --count 20m --seed 42 --header --out "$WORK/users_20m.csv"
psqlx <<'SQL'
DROP TABLE IF EXISTS users;
CREATE TABLE users (
  id            bigint       NOT NULL,
  username      text         NOT NULL,
  email         text         NOT NULL,
  country       char(2)      NOT NULL,
  plan          text         NOT NULL,
  created_at    timestamptz  NOT NULL,
  last_login_at timestamptz,
  is_active     boolean      NOT NULL
);
SQL
```

**Predict first (write it down).** Heap bytes per row = 24 (tuple header, padded) + 4 (line pointer) + data with alignment.
Data estimate: 8 (id) + ~11 (username, 1-byte header + ~10) + ~26 (email) + 3 (char(2) with 1-byte header) + ~5 (plan) +
8 + 8 (timestamps) + 1 (bool), plus alignment padding of up to about 6 bytes. Sum, then divide the usable page
bytes (8,192 minus a 24-byte page header) by the row size to get rows per page; pages x 8 KiB is the heap size. Do the same for a B-tree
on `id` (about 16 bytes per entry plus pointer, at about 90% leaf fill) and on `email` (about 8 + padded key + pointer).

**Tasks.**

1. Load: `time psqlx -c "COPY users FROM STDIN WITH (FORMAT csv, HEADER true)" < "$WORK/users_1m.csv"`. Record rows/s.
2. `ANALYZE users;` then measure the heap:
   ```sql
   SELECT count(*) AS n,
          pg_relation_size('users') AS heap_bytes,
          pg_relation_size('users') / count(*)::numeric AS heap_bytes_per_row,
          (SELECT avg(pg_column_size(u.*)) FROM users u) AS avg_row_datum_bytes
   FROM users;
   SELECT relpages, reltuples::bigint FROM pg_class WHERE relname = 'users';
   ```
3. Add indexes one at a time and record the size increment and the build time (`\timing on` in an interactive psql
   session, or use `time`):
   ```sql
   ALTER TABLE users ADD PRIMARY KEY (id);
   CREATE UNIQUE INDEX users_email_uq ON users (email);
   CREATE INDEX users_country_plan_ix ON users (country, plan);
   SELECT indexrelid::regclass AS index, pg_relation_size(indexrelid) AS bytes
   FROM pg_index WHERE indrelid = 'users'::regclass;
   SELECT pg_size_pretty(pg_relation_size('users'))       AS heap,
          pg_size_pretty(pg_indexes_size('users'))        AS indexes,
          pg_size_pretty(pg_total_relation_size('users')) AS total;
   ```
4. Compute the **index multiplier** `(heap + indexes) / heap` and the **CSV-to-PostgreSQL ratio** `total / csv_bytes`.
5. Compare your prediction with each measurement; report the percent error for heap, each index and total.
6. Extrapolate: 100M rows (the lesson's scale) and 500M rows, with replication x2 (primary + one replica) and 60% max fill.
   State the disk you would provision.
7. Check how skew shows up in the planner's statistics: `SELECT most_common_vals, most_common_freqs FROM pg_stats WHERE tablename = 'users' AND attname = 'country';`
   Compare the top frequency with Lab 4 step 7.

**What to measure.** `load_rows_per_sec`; `heap_bytes_per_row`; each index's bytes and bytes per row; `index_multiplier`;
`pg_over_csv_ratio`; `prediction_error_pct`.

**Expected observations (hardware-dependent only for timings).**

* Heap: roughly 95-125 bytes per row (about 100-125 MB per 1M rows); `avg_row_datum_bytes` about 85-105. Your prediction
  should be within 20-30%.
* PK on a sequential bigint: about 20-23 bytes per row (about 21 MB per 1M). The unique email index: 40-55 bytes per
  row (the key is variable length text). The `(country, plan)` index: roughly 10-25 bytes per row. PostgreSQL 13+ B-tree deduplication can store a
  duplicate key once with a list of row pointers, but a quick 50,000-row trial of this schema with three countries and two plans
  still gave about 23 bytes per row, so do not assume a large saving: measure it, then rebuild with
  `CREATE INDEX ... WITH (deduplicate_items = off)` on a copy and compare.
* Index multiplier: 1.5-1.9x (a 50,000-row trial of this schema gave heap 107 bytes per row, average row datum 86, primary key 23, email 41, and a total of 1.8x the heap). Heap alone: 0.9-1.3x the CSV size (timestamps shrink from 20 characters to 8 bytes, but
  every row adds about 28 bytes of header and line pointer); heap plus indexes: 1.5-2x the CSV size.
* COPY load without indexes: roughly 100k-600k rows/s in a container (hardware-dependent); building indexes afterwards
  is faster than loading with them in place (try it on a second copy of the table to confirm).
* Full path: 20x everything. PK build on 20M rows: tens of seconds to a few minutes.

**Break it.** Bloat and the cost of an update-heavy workload.

```sql
SELECT pg_size_pretty(pg_total_relation_size('users')) AS before;
UPDATE users SET last_login_at = now() WHERE id % 5 = 0;      -- 20% of rows
SELECT pg_size_pretty(pg_relation_size('users')) AS heap_after_update, n_dead_tup, n_live_tup
FROM pg_stat_user_tables WHERE relname = 'users';
VACUUM (VERBOSE) users;
SELECT pg_size_pretty(pg_relation_size('users')) AS heap_after_vacuum;
VACUUM FULL users;                                            -- takes an ACCESS EXCLUSIVE lock; fine in a lab
SELECT pg_size_pretty(pg_relation_size('users')) AS heap_after_vacuum_full;
UPDATE users SET last_login_at = now();                       -- 100% of rows
SELECT pg_size_pretty(pg_relation_size('users')) AS heap_after_full_update;
```

Expect the heap to grow by roughly 10-25% after the 20% update (a 50,000-row trial gave +11%) (new row versions; some space can be reused within a page,
so the growth can be smaller if fillfactor leaves room), `n_dead_tup` to read 0 until the statistics collector catches up (re-run the query after a second or two, and note that the VACUUM log line reports how many tuples were removed), `VACUUM` to leave the file size about the same (it frees
space for reuse but does not return it to the OS), `VACUUM FULL` to shrink it back, and the 100% update to roughly double the heap (and
grow indexes only if indexed columns changed or HOT updates were impossible; compare `n_tup_hot_upd` in
`pg_stat_user_tables`). Conclusion for your estimates: add 1.2-2x headroom for bloat on update-heavy tables.

**Reflection.**

1. Your lesson-level estimate used "500 bytes per record" for the shortener. What do you now believe about the
   ratio of a hand estimate to the real on-disk row for narrow tables?
2. Which index costs most per row and is it worth it? What query would each index serve?
3. How would a 100M-row table change maintenance (index builds, VACUUM time, backup size), not just disk?

**Cleanup.**

```sh
docker compose -f infra/compose/postgres.yml down -v
rm -f "$WORK"/users_*.csv
```

---

## Lab 8: SLIs, SLOs, error budgets and burn rate on a live service

**Goal.** Define two SLIs and SLOs for an HTTP service, drive load while injecting errors and latency, compute the SLI
from raw reports, burn rate and budget consumption, and decide which burn-rate alert would have fired.

**Data volume.** A 10-minute scenario at 200 rps (120,000 requests), plus a 1-minute latency incident.

**Setup.**

```sh
sdm backend --port 9001 --name slo &  echo $! > "$WORK/backend.pid"
sdm util wait-http http://127.0.0.1:9001/health --timeout 30s
curl -s -X POST http://127.0.0.1:9001/__admin/config \
  -d '{"latency_ms": {"dist": "lognormal", "mean": 20, "p99_factor": 5}, "error_rate": 0, "max_concurrent": 64, "queue_len": 256}'
```

**Define (before measuring).** The 10-minute scenario stands in for a 30-day window (state this simplification in your notes).

| SLI | Definition (good / valid) | SLO |
|---|---|---|
| Availability | responses with status below 500, within the 1 s timeout / all requests | 99.9% |
| Latency | responses with status below 500 and latency under 150 ms / all requests | 99% |

Error budget for the 120,000-request window: availability 0.1% = **120 bad requests**; latency 1% = **1,200 slow requests**.

**Tasks.**

1. Phase 0, healthy baseline, 4 minutes (48,000 requests):
   ```sh
   sdm load http --url http://127.0.0.1:9001/ --rps 200 --duration 240s --warmup 5s --timeout 1s --report json > "$WORK/p0.json"
   jq '{sent, completed, ok_2xx, status_counts, errors, latency_ms}' "$WORK/p0.json"
   ```
2. Phase 1, the incident, 1 minute (12,000 requests) with 2% errors:
   ```sh
   curl -s -X POST http://127.0.0.1:9001/__admin/config -d '{"error_rate": 0.02}'
   sdm load http --url http://127.0.0.1:9001/ --rps 200 --duration 60s --warmup 0s --timeout 1s --report json > "$WORK/p1.json"
   curl -s -X POST http://127.0.0.1:9001/__admin/config -d '{"error_rate": 0}'
   ```
3. Phase 2, recovery, 5 minutes (60,000 requests): the phase 0 command with `--duration 300s`, output `p2.json`.
   (Warmup seconds are excluded from stats, so counted totals are slightly below 120,000; use the counted totals in
   your arithmetic.)
4. Write a small script (any language) with this contract and use it for every calculation:
   ```text
   slo-calc --slo 0.999 --good G --total T [--window-total W]
     stdout (one line): sli=<G/T> error_ratio=<1-G/T> burn_rate=<error_ratio/(1-slo)> budget_consumed=<bad/((1-slo)*W)>
     W defaults to T. budget_consumed is a fraction of the whole-window budget.
   ```
   Acceptance: `slo-calc --slo 0.999 --good 9990 --total 10000` prints `burn_rate=1.0` (within rounding);
   `slo-calc --slo 0.999 --good 9856 --total 10000` prints `burn_rate=14.4`;
   `slo-calc --slo 0.999 --good 11760 --total 12000 --window-total 120000` prints `budget_consumed=2.0`.
5. Compute the availability SLI and burn rate per phase, and `budget_consumed` of the 120,000-request window for each phase
   and in total. Count `errors.timeout`, `errors.connect` and `errors.reset` as bad, not only HTTP 5xx.
6. Latency SLI: estimate the fraction under 150 ms in each phase from the report's percentiles (or compute it exactly from
   `--out` JSON lines with `sdm util tail-lat --window 10s < file`; its input convention is listed in Tool requests).
   Phase 1 changes only the error rate, so the latency SLI should not move; confirm.
7. Latency incident (a separate 60-second run, not part of the 120,000-request tally):
   ```sh
   curl -s -X POST http://127.0.0.1:9001/__admin/config -d '{"latency_ms": {"dist": "lognormal", "mean": 80, "p99_factor": 4}}'
   sdm load http --url http://127.0.0.1:9001/ --rps 200 --duration 60s --warmup 0s --timeout 1s --report json > "$WORK/p3.json"
   curl -s -X POST http://127.0.0.1:9001/__admin/config -d '{"latency_ms": {"dist": "lognormal", "mean": 20, "p99_factor": 5}}'
   ```
   Recompute the latency SLI and its burn rate against the 99% SLO.
8. Alerting decision. Page at burn 14.4 sustained for 1 hour (2% of a 30-day budget), page at 6 for 6 hours (5%), ticket
   at 1 for 3 days (10%). Phase 1's burn rate is 20. If the incident were this error ratio for 1 hour of a real 30-day
   window, which tiers would fire, and what fraction of the monthly budget does that hour consume
   (`20 x 1 h / 720 h = 2.8%`)?

**What to measure.** `ok_2xx / completed`, `status_counts["500"]`, `errors.*`, burn rate per phase, `budget_consumed`
per phase, fraction under 150 ms per phase.

**Expected observations.**

* Phase 1: about `200 x 60 x 0.02 = 240` bad requests (plausible range 200-280; the binomial standard deviation at
  12,000 requests is sqrt(12,000 x 0.02 x 0.98) = 15.3). Burn rate in the phase: `0.02 / 0.001 = 20`.
* Against the 120-request budget, phase 1 alone consumes about 200% of the window budget (240/120): a one-minute 2%
  incident blows a 99.9% SLO for the whole window. Over the whole 10 minutes the error ratio is about
  240/120,000 = 0.2%, a window-wide burn rate of 2.
* Burn 20 exceeds 14.4, 6 and 1, so all three alert tiers would fire if it persisted for their windows. At burn 20 the
  entire 30-day budget would last `720 h / 20 = 36 h`.
* Phases 0 and 2: no 5xx. With a 1 s client timeout and a 20 ms mean, timeouts should not occur; a handful would be
  noise from the load-generator host.
* Latency incident: the fraction under 150 ms drops from above 99% to a clearly lower value. The magnitude depends on the
  backend's lognormal parameterization (read `p50` and `p99` from the report and state what fraction exceeds 150 ms);
  the injected delay is configuration, not hardware, so the direction is certain even if the magnitude varies.

**Break it.** Inject failure modes beyond a clean error rate and see what an SLI that counts only HTTP status misses:

```sh
curl -s -X POST http://127.0.0.1:9001/__admin/config -d '{"fail_mode": "hang"}'
sdm load http --url http://127.0.0.1:9001/ --rps 50 --duration 20s --timeout 1s --warmup 0s --report json | jq '{sent, ok_2xx, status_counts, errors}'
curl -s -X POST http://127.0.0.1:9001/__admin/config -d '{"fail_mode": "none"}'
curl -s -X POST http://127.0.0.1:9001/__admin/config -d '{"fail_mode": "crash_after:500"}'
sdm load http --url http://127.0.0.1:9001/ --rps 100 --duration 20s --timeout 1s --warmup 0s --report json | jq '{sent, ok_2xx, status_counts, errors}'
```

With `hang` the requests become timeouts, not 5xx responses, so a status-code SLI computed only from `status_counts`
shows nothing wrong; your SLI must count `errors.timeout` as bad. After `crash_after:500` the process stops answering
and `errors.connect` should dominate (the exact crash semantics are the backend's; report what you see). Restart the
backend before further runs (see cleanup).

**Reflection.**

1. A 99.9% SLO leaves 43.2 minutes per 30 days. A bad deploy fails 100% of requests for 10 minutes: burn rate during it
   (1,000) and the fraction of the month's budget gone (10/43.2 = 23%).
2. Why measure the SLI at the client or load balancer rather than from the app's own counters (the hang case)?
3. If the SLO were 99.99%, how would the same phase-1 incident score (burn 200), and what would that demand of detection
   and recovery time (the 30-day budget is 4.3 minutes)?

**Cleanup.** `kill "$(cat "$WORK/backend.pid")" 2>/dev/null; rm -f "$WORK"/p?.json "$WORK/backend.pid"`.

---

## Lab 9 (extension): Tail latency under fan-out

**Goal.** Verify 1 - 0.99^N empirically: a request that fans out to N backends and waits for all of them is slow far more
often than any single backend is.

**Data volume.** Each run about 2,000 fan-out requests (up to 200,000 backend calls for N = 100).

**Setup.** One heavy-tailed backend is enough, because each call draws an independent latency:

```sh
sdm backend --port 9001 --name tail &  echo $! > "$WORK/backend.pid"
sdm util wait-http http://127.0.0.1:9001/health --timeout 30s
curl -s -X POST http://127.0.0.1:9001/__admin/config \
  -d '{"latency_ms": {"dist": "lognormal", "mean": 10, "p99_factor": 10}, "error_rate": 0}'
```

**Part A: single-backend tail.**

```sh
sdm load http --url http://127.0.0.1:9001/ --rps 200 --duration 60s --warmup 5s --report json --out "$WORK/single.jsonl" > "$WORK/single.json"
jq '.latency_ms' "$WORK/single.json"
```

Record `P99` (the single-call p99; call it `T99`).

**Part B: write a fan-out client** (any language):

```text
fanout --url URL --n N --requests R --rate-per-sec Q
  behaviour: every 1/Q seconds start one "user request" that issues N parallel GET calls to URL and completes when
             all N have completed. Schedule user requests on a fixed clock (open loop); measure from the intended start.
  stdout: one number per line: the user request's latency in milliseconds (one line per user request).
  stderr: counts of failed calls.
```

Acceptance: `fanout --url http://127.0.0.1:9001/ --n 1 --requests 500 --rate-per-sec 20 | wc -l` prints 500, and for `n = 1`
the median is within 20% of the single-call median from Part A.

**Tasks.**

1. **Predict first:** for N = 1, 10, 50, 100, the fraction of user requests slower than `T99`.
   Theory: `1 - 0.99^N` = 1.0%, 9.6%, 39.5%, 63.4%.
2. Run `fanout` for N in 1, 10, 50, 100 (`--requests 2000 --rate-per-sec 5` keeps the backend at 5 x N calls/s, at most 500 rps).
   Pipe each into a file and compute with `sdm util histogram`; count lines above `T99`:
   ```sh
   fanout --url http://127.0.0.1:9001/ --n 50 --requests 2000 --rate-per-sec 5 > "$WORK/fan50.txt"
   sdm util histogram "$WORK/fan50.txt"
   awk -v t="$T99" '$1 > t {c++} END {printf "%.3f\n", c/NR}' "$WORK/fan50.txt"
   ```
3. Plot or tabulate the observed fraction against theory. Then compute the **user-visible median** for N = 100 and
   compare with `T99`.
4. Mitigation experiment: change the client to **hedge** (send a duplicate call after a delay of `T95`, use the first
   response). Run N = 50 again. Report the observed slow fraction and the extra load (calls issued / calls needed).
   (`T95` comes from the Part A distribution; the load report may not print p95: use `sdm util histogram` on the
   `--out` file's latency column, or pick between `p90` and `p99`.)

**What to measure.** `slow_fraction(N)` versus `1 - 0.99^N`; median of the fan-out latency versus `T99`; hedged slow fraction;
`extra_load_pct`.

**Expected observations.**

* `slow_fraction` within about 25% (relative) of theory for each N (2,000 samples: for N = 1 the count is about 20, so
  the relative error there is large; the trend, not the first point, is the test). It is a statistical statement, so
  compare using a binomial range.
* For N = 100 the median fan-out latency exceeds `T99` of a single call (the theory says 63% of requests do).
* Hedging at `T95` cuts the slow fraction at N = 50 by several times (the probability that both copies are slow is about
  the product of two small probabilities, if the delays are independent) for roughly 5% extra load.
* If the backend saturates (above its capacity) the measurements are invalid: check `GET /__admin/stats` for rejections
  and `jq .status_counts` for 503s.

**Break it.** Make the tails correlated: set `{"cpu_ms": 5, "max_concurrent": 4, "queue_len": 100}` on the backend and rerun N = 50.
All calls now queue behind each other, so slowness is no longer independent per call; slow fraction moves far from `1 - 0.99^N`
and the load itself creates the tail. Explain which assumption of the formula broke.

**Reflection.**

1. Why is `1 - 0.99^N` an optimistic floor when tail events are correlated (shared GC pauses, one slow disk, a shared dependency)?
2. Which levers reduce the fan-out tail without reducing N: hedging, timeouts with partial results, replicas, caching?
   Price each in extra load.
3. In a feed design that merges 200 sources on read, what does this table say about the pull strategy?

**Cleanup.** `kill "$(cat "$WORK/backend.pid")"; rm -f "$WORK"/fan*.txt "$WORK"/single.* "$WORK/backend.pid"`.

---

## Lab 10 (extension): Cache sizing from a Zipf trace, and the scan that ruins it

**Goal.** Verify the lesson's claim that caching the hottest few percent of keys serves most reads, find the capacity
at which the curve flattens, compare eviction policies, and see a one-time scan destroy a recency-based cache.

**Data volume.** Quick path: keyspace 1M, trace 2M accesses (a few seconds). Full path: keyspace 10M, trace 50M.

**Setup.** Common setup.

```sh
sdm gen keys --keyspace 1m --dist zipf:1.1 --read-ratio 1.0 --count 2m --seed 7 --no-header --out "$WORK/keys_z11.csv"
sdm gen keys --keyspace 1m --dist zipf:0.8 --read-ratio 1.0 --count 2m --seed 7 --no-header --out "$WORK/keys_z08.csv"
sdm gen keys --keyspace 1m --dist uniform  --read-ratio 1.0 --count 2m --seed 7 --no-header --out "$WORK/keys_uni.csv"
head -3 "$WORK/keys_z11.csv"
```

If `sdm sim cache` rejects a headerless trace, regenerate with `--header`; the trace columns are
`ts_offset_ms,op,key`.

**Predict first (ideal static cache).** For Zipf with exponent s over N = 1,000,000 keys, the hit ratio of a cache holding
the C hottest keys is `H(C,s) / H(N,s)` (generalized harmonic numbers). Computed values for you to check later
(compute them yourself with a 5-line script or spreadsheet to confirm):

| Cache capacity (keys) | % of keyspace | s = 1.1 | s = 0.8 | uniform |
|---|---|---|---|---|
| 1,000 | 0.1% | 69% | 21% | 0.1% |
| 10,000 | 1% | 82% | 36% | 1% |
| 100,000 | 10% | 92% | 61% | 10% |
| 200,000 | 20% | 95% | 71% | 20% |

**Tasks.**

1. Hit-ratio curve for LRU:
   ```sh
   sdm sim cache --policy lru --capacity 1000 --trace "$WORK/keys_z11.csv" --sweep "1000,10000,100000,200000"
   ```
   Repeat for `keys_z08.csv` and `keys_uni.csv`.
2. Compare with the ideal table. A finite trace of 2M accesses has a cold-start cost: the first reference to each
   distinct key is a miss. Compute the maximum possible hit ratio of the trace: `1 - distinct_keys / 2,000,000`.
   (`cut -d, -f3 "$WORK/keys_z11.csv" | sort -u | wc -l` gives the distinct keys.)
3. Policy comparison at capacity 10,000 on the `zipf:1.1` trace: `lru, lfu, fifo, clock, random, 2q, arc`. Tabulate.
4. Memory: for capacity 100,000 keys of 300-byte values plus 80 bytes overhead each, compute the cache RAM
   (100,000 x 380 B = 38 MB) and at 10M keys (3.8 GB). Decide what fits on a 16 GB cache node.
5. Convert to database load: with 11,600 peak reads/s (the shortener) and the measured hit ratio at 1% capacity, compute the
   miss rate that reaches the database, and the miss rate when the cache is cold (0%).

**What to measure.** `hit_ratio` per (trace, policy, capacity); ratio to ideal; `db_qps_warm`, `db_qps_cold`.

**Expected observations.**

* `zipf:1.1`: LRU is below the ideal static set (82% at 1% capacity) because it is not the optimal set and because a
  2M-access trace has cold-start misses. A pure-Python LRU simulation of an ideal Zipf(1.1) sampler produced about
  60% / 75% / 87% / 89% at 1,000 / 10,000 / 100,000 / 200,000 keys, and about 221,000 distinct keys in the trace
  (maximum possible hit ratio 89%). Expect the same shape within a few points; the plateau at 200,000 is the
  cold-start ceiling, not a property of LRU.
* `zipf:0.8`: the curve is far flatter (ideal 36% at 1% capacity; the same simulation gave about 10% / 23% / 48% / 58%):
  same tool, different conclusion: **the skew parameter
  decides whether a cache is worth it**, which is why you measure access skew before choosing.
* Uniform: hit ratio about equal to the capacity fraction; a cache is nearly useless.
* Policies: on a stationary Zipf trace, LFU/ARC/2Q at or slightly above LRU; FIFO and random a few points below LRU. The
  differences are small relative to the effect of capacity.
* Database load: with a 75% hit ratio (1% capacity), `11,600 x 0.25 = 2,900` reads/s reach the database; with a cold
  cache all 11,600 do, a 4x jump (a 90% hit ratio would make it 10x): size the database for the cold case or add a
  warm-up plan.

**Break it.** Insert a one-time sequential scan (a batch job or a crawler) in the middle of the trace, using keys that never
occur elsewhere, and compare policies:

```sh
head -n 1000000 "$WORK/keys_z11.csv" > "$WORK/keys_scan.csv"
awk 'BEGIN { for (i = 0; i < 300000; i++) printf "%d,GET,scan%d\n", 1000000 + i, i }' >> "$WORK/keys_scan.csv"
tail -n +1000001 "$WORK/keys_z11.csv" >> "$WORK/keys_scan.csv"
for p in lru lfu 2q arc; do echo $p; sdm sim cache --policy $p --capacity 10000 --trace "$WORK/keys_scan.csv"; done
```

(Adapt the `awk` output to the exact column format of your trace if `head -3` shows differently, for example a different
`op` token.) LRU should lose a noticeable share of its hit ratio after the scan because 300,000 one-time keys flush the hot
set; LFU, 2Q and ARC should lose less. Report the difference versus the clean trace.

**Reflection.**

1. For which of the five project products is skewed read access plausible, and for which is it not? What would you measure first in production?
2. What does the cold-versus-warm database load say about deploys that restart cache nodes?
3. Why might the right answer for a very flat curve be to buy a bigger database instead of a cache?

**Cleanup.** `rm -f "$WORK"/keys_*.csv`.

---

## Tool requests

Capabilities that would have made these labs simpler. Not invented in the labs; listed per CONVENTIONS.md.

1. `sdm bench mem --kib N` and `sdm bench syscall` and `sdm bench fsync --path P --mode ...`: built-in versions of the
   probes in Labs 1 and 2 so that learners who do not want to write them can still get the numbers (the exercise of
   writing them remains valuable, but should be optional).
2. A documented JSON schema for `sdm load http --report json` (exact key names, nesting of `latency_ms`, `status_counts`,
   `errors`), plus a `p95` field. The labs read fields named in CONTRACT.md; a published schema removes guesswork.
3. `sdm util tail-lat` input convention: state whether it reads stdin or takes FILE, and its output columns.
4. `sdm load http --fanout N` (issue N parallel calls per scheduled request and report the max latency) for Lab 9.
5. IMPLEMENTED: `sdm util slo-calc` (good, total, SLO, window to burn rate and budget) and an `--slo-latency-ms T` option on `load` that
   reports the fraction under T for Lab 8.
6. `sdm gen ... --stats` (print bytes per row, per-column byte share and skew summary instead of requiring `cut`, `sort`).
7. A statement in CONTRACT.md of how `sdm proxy` applies `latency_ms` (per direction, per chunk, or per connection), and
   whether `drop_rate` applies per connection or per read; Lab 3 currently determines this empirically.
8. Backend `GET /metrics` in Prometheus text format (to reuse the observability stack in Lab 8).
9. `sdm sim cache` input convention: header or no header, and a flag to print only the hit ratio.
