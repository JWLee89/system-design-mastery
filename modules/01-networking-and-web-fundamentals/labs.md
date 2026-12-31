# Module 01 labs: networking and web fundamentals

Ten labs, each 45-120 minutes. Do them in order on days 1-6 of the plan in `README.md` Section 14. All labs are
language-agnostic: where you must write a program, the lab specifies behaviour (HTTP, files, CLI, metrics) and an
acceptance check, never a language.

All expected observations are **predictions with ranges**. Where a number depends on your CPU, kernel or Docker
runtime it is flagged "(hardware-dependent)". Your job is to write your own prediction first, then measure, then
explain every gap larger than the stated range. A lab with no gap analysis is not finished.

## 0. Common setup (once)

```sh
cd <path-to>/system-design-mastery
cargo build --release --manifest-path tools/Cargo.toml
export PATH="$PWD/tools/target/release:$PATH"
export REPO="$PWD"
sdm --help                                   # sanity check
mkdir -p /tmp/sdm-m01                        # scratch space for configs and results (outside the repo)
```

Platform notes:

* Linux tools (`ss`, `tcpdump`, `nstat`, `dig`) are used through the `nicolaka/netshoot` image, attached to the
  network namespace of the container you want to inspect:
  `docker run --rm --net container:<name> --cap-add NET_ADMIN --cap-add NET_RAW nicolaka/netshoot <command>`.
  On Linux hosts you may run them directly; on macOS this is the only way to see Linux kernel behaviour.
* Docker Desktop publishes container ports through a host-side forwarder that terminates TCP itself. So **handshake
  timing and TIME_WAIT behaviour measured from the macOS host to a published port is not the kernel behaviour you
  are studying.** Labs that care run the client in a container on the same Compose network.
* Compose project names come from the compose files (`name: sdm-nginx`), so the network is `sdm-nginx_default` and
  containers are `sdm-nginx-backend1..4` and `sdm-nginx`.
* Run `sdm` commands with explicit `--seed` where a generator is used. `sdm load` has no seed flag; its
  scheduling is deterministic given the options, and sampling from `--path-file` is uniform (run twice and
  compare to see the noise).
* The `sdm` subcommands are specified in `tools/CONTRACT.md`. If a subcommand prints `not implemented`, the
  toolbox is behind the contract; do the lab's calculation part and come back.

Results from every lab go into a `/tmp/sdm-m01/labN-results.md` file you keep for the project's design doc appendix.

---

## Lab 1: Anatomy of a request (handshake, states, where time goes)

**Goal.** See, packet by packet and number by number, what the README's round-trip diagrams claim: a fresh
connection costs a handshake, a reused one does not, and a stalled server still completes handshakes.

**Prerequisites / setup.**

```sh
docker compose -f $REPO/infra/compose/nginx.yml up -d --build
sdm util wait-http http://localhost:9111/health --timeout 90s
docker run --rm --network sdm-nginx_default nicolaka/netshoot curl -s http://sdm-nginx-backend1:9000/
```

**Tasks.**

1. Timing breakdown from inside the Compose network (so the host forwarder is out of the path):

   ```sh
   docker run --rm --network sdm-nginx_default nicolaka/netshoot curl -s -o /dev/null \
     -w 'dns=%{time_namelookup} connect=%{time_connect} ttfb=%{time_starttransfer} total=%{time_total}\n' \
     http://sdm-nginx-backend1:9000/work?ms=20
   ```
   Run it 10 times. Record `connect`, and `ttfb - connect` (server think time plus 1 RTT).
2. Capture a fresh connection and a reused one. Terminal A (backend1's namespace):

   ```sh
   docker run --rm --net container:sdm-nginx-backend1 --cap-add NET_ADMIN --cap-add NET_RAW nicolaka/netshoot \
     tcpdump -nn -i any -c 40 'tcp port 9000'
   ```
   Terminal B: one `curl` invocation with two URLs on the same connection (curl reuses it), then a separate
   invocation:

   ```sh
   docker run --rm --network sdm-nginx_default nicolaka/netshoot \
     curl -s -o /dev/null -o /dev/null http://sdm-nginx-backend1:9000/ http://sdm-nginx-backend1:9000/work?ms=5
   ```
   In the capture, label each packet: `[S]`, `[S.]`, `[.]`, `[P.]`, `[F.]`, `[R]`. Count SYNs for the two-URL
   invocation (expect 1).
3. Socket states. While running `sdm load http --url http://localhost:9111/ --rps 200 --duration 30s --keepalive off`
   (this lab only needs the numbers; the host-forwarder caveat applies, so treat them as qualitative), run in another
   terminal:

   ```sh
   docker run --rm --net container:sdm-nginx-backend1 nicolaka/netshoot ss -tan state time-wait | wc -l
   docker run --rm --net container:sdm-nginx-backend1 nicolaka/netshoot ss -s
   ```
4. Listen queue. `ss -ltn` in the backend namespace: note `Recv-Q` (current accept queue) and `Send-Q` (configured
   maximum) for port 9000.

**What to measure.** `connect` (ms), `ttfb - connect` (ms), packets in handshake (count), SYN count per
invocation, TIME_WAIT count on each side, listen `Send-Q`.

**Expected observations.** (hardware-dependent) Inside a Docker bridge `connect` is 0.05-0.5 ms and `ttfb - connect`
is 20 ms plus 0.1-1 ms. The handshake is exactly three packets (`S`, `S.`, `.`). Task 2's two-URL invocation
shows one handshake and two request/response exchanges. After the `keepalive off` run the TIME_WAIT sockets sit on
whichever side closed first; record which side and explain with the state diagram in README 3.1.
`Send-Q` for the listener is the backlog the server asked for, capped by `net.core.somaxconn`.

**Break it.** Freeze the application but not its kernel:

```sh
docker compose -f $REPO/infra/compose/nginx.yml pause backend1
docker run --rm --network sdm-nginx_default nicolaka/netshoot \
  curl -s -o /dev/null --connect-timeout 3 --max-time 4 \
  -w 'connect=%{time_connect} ttfb=%{time_starttransfer} total=%{time_total} code=%{http_code}\n' \
  http://sdm-nginx-backend1:9000/
docker run --rm --net container:sdm-nginx-backend1 nicolaka/netshoot ss -ltn
```
Then open far more connections than the accept queue holds. Run the load generator in the `sdm:local` image (built by the compose file) on the same network:

```sh
docker run --rm --network sdm-nginx_default sdm:local load http \
  --url http://sdm-nginx-backend1:9000/ --rps 2000 --duration 10s --timeout 2s --concurrency 4000
```
and, from another terminal, watch `ss -ltn` (in `container:sdm-nginx-backend1`) and the client's `errors{timeout,connect}`.

Prediction to write down first: does `connect` succeed against a frozen process? Expected: **yes** (kernel completes
the handshake until the accept queue is full), then `ttfb` never arrives (`code=000`, curl exit 28). Once the
queue is full, new connects stall with latency clusters at about 1 s and 3 s (SYN retransmits).

**Reflection.**

1. Why can a TCP connect succeed against a hung process, and what does that mean for health checks that only
   test "port open"?
2. Which timeout (connect or read) catches the frozen-process case?
3. In the capture, which side sent the first `FIN` for a `Connection: close` request, and where is TIME_WAIT?

**Cleanup.**

```sh
docker compose -f $REPO/infra/compose/nginx.yml unpause backend1 2>/dev/null
docker compose -f $REPO/infra/compose/nginx.yml down -v
```

---

## Lab 2: What a connection costs as RTT grows (keep-alive on vs off)

**Goal.** Measure the benefit of connection reuse and compare it to the round-trip model: a fresh connection costs
`handshake + request` round trips, a reused one costs one. Validate the model against the fault-injecting proxy
and learn how faithfully the proxy emulates distance.

**Prerequisites / setup.**

```sh
sdm backend --port 8090 --name origin &
sdm proxy --listen :8091 --upstream 127.0.0.1:8090 --admin :8092 &
sdm util wait-http http://127.0.0.1:8091/health --timeout 20s
```
Data volume: ~100 rps x 20 s = 2,000 requests per cell, 14 cells (7 latencies x 2 modes) = 28,000 requests. Quick path
(10 s per cell) is fine; the full path adds a 60 s run per cell for stable p99.

**Tasks.**

1. Calibrate the emulation. For each injected `latency_ms` L in `0, 10, 25, 50, 100`:
   ```sh
   curl -s -X POST http://127.0.0.1:8092/faults -d "{\"latency_ms\": $L}"
   curl -s http://127.0.0.1:8092/faults
   curl -s -o /dev/null -w "connect=%{time_connect} ttfb=%{time_starttransfer}\n" http://127.0.0.1:8091/
   ```
   The `connect` value tells you whether the proxy delays connection establishment (it accepts TCP locally, so it
   probably does **not**). Record it. Define `RTT_eff` as the extra `ttfb` seen on a reused connection (one request/response
   exchange) compared with L = 0.
2. For each L run both modes and keep the JSON:
   ```sh
   for ka in on off; do
     sdm load http --url http://127.0.0.1:8091/ --rps 100 --duration 20s --warmup 3s \
       --keepalive $ka --timeout 5s --report json --out /tmp/sdm-m01/lab2-L$L-$ka.json
   done
   ```
3. Build a table `L, keepalive, achieved_rps, p50, p99, errors`. Predict first. Model: `on = RTT_eff + base`,
   `off = on + handshake_cost` where `handshake_cost` is 1 `RTT_eff` on a real network but is whatever the proxy does
   with a new upstream connection here.
4. Load the table into Postgres and compute ratios (optional, ties to the project's analysis step):
   ```sh
   docker compose -f $REPO/infra/compose/postgres.yml up -d
   docker compose -f $REPO/infra/compose/postgres.yml exec -T postgres psql -U app app -c \
     "CREATE TABLE IF NOT EXISTS bench (latency_ms int, keepalive boolean, rps numeric, p50_ms numeric, p99_ms numeric, errors int)"
   docker compose -f $REPO/infra/compose/postgres.yml exec -T postgres psql -U app app -c \
     "\copy bench FROM STDIN WITH (FORMAT csv, HEADER true)" < /tmp/sdm-m01/lab2-table.csv
   docker compose -f $REPO/infra/compose/postgres.yml exec -T postgres psql -U app app -c \
     "SELECT latency_ms,
             max(p50_ms) FILTER (WHERE keepalive)     AS p50_on,
             max(p50_ms) FILTER (WHERE NOT keepalive) AS p50_off,
             round(max(p50_ms) FILTER (WHERE NOT keepalive) / max(p50_ms) FILTER (WHERE keepalive), 2) AS ratio
        FROM bench GROUP BY latency_ms ORDER BY latency_ms"
   ```
   (`lab2-table.csv` has the header `latency_ms,keepalive,rps,p50_ms,p99_ms,errors` and `true`/`false` for the boolean.)

**What to measure.** `latency_ms.p50`, `latency_ms.p99`, `achieved_rps`, `errors`, `dropped_client` per cell; ratio
`p50_off / p50_on`; `RTT_eff` per L.

**Expected observations.** (hardware-dependent) At L = 0 on loopback both modes are sub-millisecond; `off` is slower by
a factor of about 1.2-5 (syscalls and socket setup, no network time). As L grows, `on` grows by roughly `RTT_eff`
(likely `L` to `2L` depending on whether latency is applied per direction), and the `off`-minus-`on` gap is
either about one `RTT_eff` (the proxy emulates the handshake) or stays near its L = 0 value (the proxy does not).
Either outcome is a valid finding; what is falsified is "off is faster than on at any L". For a real internet path the
model predicts the gap equals one RTT for HTTP and two for HTTPS with TLS 1.3 (3 vs 1 RTT to first byte); state in
your notes which of these your emulation can and cannot validate. `achieved_rps` stays near 100 in every cell.

**Break it.** Keep L = 25 and inject faults while load runs (keepalive on, then off):

```sh
curl -s -X POST http://127.0.0.1:8092/faults -d '{"drop_rate": 0.05}'     # connections cut mid-stream
curl -s -X POST http://127.0.0.1:8092/faults -d '{"blackhole": true}'     # accept, never forward
curl -s -X POST http://127.0.0.1:8092/faults -d '{"refuse": true}'        # close immediately
curl -s -X DELETE http://127.0.0.1:8092/faults
```
Expected: with `drop_rate` the `errors.reset` count is higher and p99 is worse with keep-alive **off** (more connections
exposed to the fault, one per request) or hidden by the client's single retry on a stale connection with it **on**; with
`blackhole` every request ends at `--timeout` (p50 and p99 both about 5 s, `errors.timeout` about equal to `sent`); with `refuse`
`errors.connect` or `errors.reset` is about equal to `sent` and latency is tiny. Explain why the p99 under blackhole is a
poor description of the system.

**Reflection.**

1. Where does the open-loop generator's "latency from the intended send time" change what you see versus a closed-loop tool?
2. At 150 ms RTT, what do HTTPS with TLS 1.2 and TLS 1.3 cost per fresh connection, and per reused one?
3. What would you have to change in this setup to make the proxy a faithful handshake emulator (see Tool requests)?

**Cleanup.**

```sh
kill %1 %2 2>/dev/null; docker compose -f $REPO/infra/compose/postgres.yml down -v
```

---

## Lab 3: Ephemeral ports and TIME_WAIT: the connection-rate ceiling

**Goal.** Reproduce "Cannot assign requested address" under connection churn and verify the ceiling
`ports / 60 s` from README 3.5, using a deliberately small port range so the experiment finishes in minutes.

**Prerequisites / setup.** Linux semantics needed: run the load generator in a container with its own network
namespace and a narrowed range of **1,000** ports (`net.ipv4.ip_local_port_range` is a namespaced sysctl that
Docker allows with `--sysctl`).

```sh
docker compose -f $REPO/infra/compose/nginx.yml up -d --build
sdm util wait-http http://localhost:9111/health --timeout 90s
```
Prediction (write it down): ceiling = 1,000 / 60 = **16.7 new connections/s** to one destination when the client closes
first. Because a port consumed at time t is only free again at t + 60 s, the failures come in cycles (see Expected observations).

**Tasks.**

1. Start the generator detached, `--keepalive off` (the client closes first, so it holds TIME_WAIT), 30 req/s for 120 s:
   ```sh
   docker run -d --name sdm-loadgen --network sdm-nginx_default --sysctl net.ipv4.ip_local_port_range="32768 33767" \
     sdm:local load http --url http://sdm-nginx-backend1:9000/ --rps 30 --duration 120s --keepalive off \
     --interval 5s --timeout 2s --report json
   ```
2. Every 10 s sample the namespace:
   ```sh
   docker run --rm --net container:sdm-loadgen nicolaka/netshoot sh -c \
     'echo timewait=$(ss -tan state time-wait | tail -n +2 | wc -l); sysctl net.ipv4.ip_local_port_range'
   ```
3. When finished: `docker logs sdm-loadgen` (per-interval stats plus final JSON). Find the interval in which
   `errors.connect` first appears and the steady-state successful rate afterwards.
4. Repeat with `--keepalive on` and with the range `1024 65535` at 500 rps for 60 s (prediction: ceiling
   64,512 / 60 = 1,075/s, so no failures at 500 rps, and failures at 1,500 rps).

**What to measure.** TIME_WAIT count over time, first-failure time `t_f`, steady `ok_2xx` rate per second,
`errors.connect`.

**Expected observations.** At 30 rps the 1,000 ports are consumed in about 33 s, so `t_f` is **30-40 s**
(failures begin when no port is free, i.e. at about `1000 / 30`). The ports consumed during seconds 0-33 are released
during seconds 60-93, so the per-second success series is a **cycle**: about 30/s for ~33 s, about 0/s for ~27 s, repeating roughly
every 60 s. The long-run average success rate is **15-18/s** (about `ports / 60`). TIME_WAIT count plateaus at about 1,000. With keep-alive on, TIME_WAIT stays near zero and there are no failures
at any rate the backend can serve. With the 1024-65535 range you should see no failures at 500 rps and failures from the first
minute at 1,500 rps (`64,512` ports consumed in about 43 s). The server's own TIME_WAIT count is near zero because the client closed first.

**Break it.** Turn the problem around: make the **server** close first. Add `--header "Connection: close"` to the
load command (the server then performs the active close; look at `ss` in `container:sdm-nginx-backend1`). Prediction:
the client namespace no longer accumulates TIME_WAIT and the client-side ceiling disappears, while the server now holds the
TIME_WAIT sockets (cheap for it, because every client has a different source address). If the header changes nothing in your
setup, record that and explain which side closed.

**Reflection.**

1. Why does the ceiling depend on the number of distinct destination `(ip, port)` pairs but not on the backend's speed?
2. List the mitigations in order of preference and give the reason `tcp_tw_recycle` is not on the list.
3. A service calls its database through one VIP at 2,000 new connections/s with the default range. What happens, and in
   how many seconds?

**Cleanup.**

```sh
docker rm -f sdm-loadgen 2>/dev/null
docker compose -f $REPO/infra/compose/nginx.yml down -v
```

---

## Lab 4: Nagle and delayed ACK (write-write-read)

**Goal.** Reproduce a consistent +40 ms per request caused by Nagle interacting with delayed ACK, then eliminate it with
one write or `TCP_NODELAY`.

**Prerequisites / setup.** Write a small probe program (any language) with this behaviour:

* CLI: `nagle-probe HOST PORT MODE N` where `MODE` is one of `split`, `split-nodelay`, `single`.
* Opens **one** TCP connection and performs `N` sequential HTTP/1.1 requests on it (`GET /` with `Host` header).
* `split`: writes the request head (`GET / HTTP/1.1\r\nHost: x\r\n`) with one write call and the final `\r\n` with a second write call, Nagle left at
  its default (enabled). `split-nodelay`: same two writes with `TCP_NODELAY` set. `single`: one write containing the whole request, Nagle enabled.
* Reads the complete response (use `Content-Length`) before the next request.
* Prints one line per request: the elapsed microseconds from first write to last response byte.
* Acceptance check: all `N` responses have status 200 (print a count to stderr); `single` mode output piped to
  `sdm util histogram -` shows p50 below 5 ms.

Run it where the kernel is Linux: on a Linux host against `localhost:9111`, on macOS inside a Linux container with your
language's toolchain image attached to `sdm-nginx_default`, targeting `sdm-nginx-backend1:9000`.

```sh
docker compose -f $REPO/infra/compose/nginx.yml up -d --build
sdm util wait-http http://localhost:9111/health --timeout 90s
```
Data volume: `N = 200` requests per mode, 3 modes; 20 seconds of wall time in the bad case.

**Tasks.**

1. Run each mode, skipping the first 10 requests of each run (Linux starts a connection in quick-ACK mode, so the stall appears after
   a few exchanges): `nagle-probe HOST PORT split 200 | tail -n +11 | sdm util histogram -`. Repeat for `split-nodelay` and `single`.
2. Capture one `split` run with `tcpdump` (as in Lab 1) and find the gap of about 40 ms between the two small segments of one request.
3. Introduce RTT: run through `sdm proxy` with `latency_ms` 10 (as in Lab 2) and repeat `split` and `single`.

**What to measure.** p50, p90, p99 of per-request latency per mode; inter-packet gap in the capture.

**Expected observations.** (kernel-dependent) `split`: p50 about **40 ms** (35-45 ms on common Linux kernels; some stacks show 200 ms),
and p99 about equal (a tight distribution, because the delay is a timer, not noise). `split-nodelay` and `single`: p50 about
**0.1-1 ms** on a bridge network. Throughput of a single connection is `1 / latency`: about 25 requests/s for `split` versus
1,000-10,000/s for the others. With 10 ms injected latency both modes add the RTT; the `split` penalty stays about 40 ms but its exact value
changes (record it).

**Break it.** Put the fix in the wrong place: set `TCP_NODELAY` but write the request in **five** small writes
(method, space, path, version, headers). Prediction: latency is fine, but the packet count in tcpdump is five times higher. Then
disable `TCP_NODELAY` and use one write per message: fine. State the two independent fixes.

**Reflection.**

1. Why does the stall appear only after a few requests on a connection?
2. Which common client-library patterns produce write-write-read, and how would you find them in a production trace?
3. When is Nagle the right default?

**Cleanup.**

```sh
docker compose -f $REPO/infra/compose/nginx.yml down -v
```

---

## Lab 5: The idle-timeout mismatch (the classic intermittent 502)

**Goal.** Reproduce the race between a server closing an idle keep-alive connection and a client reusing it, and verify the
rule "inner/server idle timeout must exceed the client/LB idle timeout".

**Prerequisites / setup.** An nginx container plays "server with a short keep-alive timeout" in front of the backend;
`sdm load` plays the client (it reuses connections and retries once on a stale one).

```sh
docker compose -f $REPO/infra/compose/nginx.yml up -d --build
sdm util wait-http http://localhost:9111/health --timeout 90s
cat > /tmp/sdm-m01/idle.conf.tpl <<'EOF'
events { worker_connections 1024; }
http {
  log_format kv 'conn=$connection reqs=$connection_requests status=$status';
  access_log /dev/stdout kv;
  upstream app { server sdm-nginx-backend1:9000; keepalive 8; }
  server {
    listen 8095;
    keepalive_timeout __T__;
    location / { proxy_pass http://app; proxy_http_version 1.1; proxy_set_header Connection ""; }
  }
}
EOF
start_idle() {   # usage: start_idle 500ms
  docker rm -f sdm-idle >/dev/null 2>&1
  sed "s/__T__/$1/" /tmp/sdm-m01/idle.conf.tpl > /tmp/sdm-m01/idle.conf
  docker run -d --name sdm-idle --network sdm-nginx_default -p 8095:8095 \
    -v /tmp/sdm-m01/idle.conf:/etc/nginx/nginx.conf:ro nginx:1.27 >/dev/null
  sleep 1
}
```
Traffic is one request per second, so the client's idle gap before each reuse is about **1.0 s**.

**Tasks.**

1. For each server timeout T in `500ms`, `3s`, `1s`: `start_idle T`, then
   ```sh
   sdm load http --url http://localhost:8095/ --rps 1 --duration 40s --keepalive on --timeout 3s --report json \
     --out /tmp/sdm-m01/lab5-$T.json
   docker logs sdm-idle 2>&1 | awk '{print $2}' | sort | uniq -c | sort -rn | head
   docker logs sdm-idle 2>&1 | awk '{print $1}' | sort -u | wc -l          # distinct connections
   ```
   The `reqs=` field is how many requests that connection has served; `reqs=1` on every line means every request used a new connection.
2. Predict, before running, the dominant `reqs=` value for each T: with `500ms` the server always closes before the next request
   (idle 1.0 s > 0.5 s): every line `reqs=1`. With `3s` one connection serves all 40: `reqs` counts 1..40. With `1s`
   (about equal to the gap) a **race**: because the client's gap is 1.0 s minus the response time, most requests slip in just before the close, and a minority lose the race.
3. Look at the client report: `ok_2xx` vs `sent`, `errors.reset`. Explain why `ok_2xx` is likely to equal `sent` in all three
   cases (hidden retry) even though connections were being killed.
4. Capture with `tcpdump` in `container:sdm-idle` (filter `tcp port 8095`) during the `1s` run and find a `[R]` (reset) following a request
   that arrived after a `[F.]`.

**What to measure.** Distribution of `reqs=` values, count of connections (distinct `conn=`), `errors.reset`, `ok_2xx / sent`, RST count in the capture.

**Expected observations.** `500ms`: about 40 distinct connections, all `reqs=1`. `3s`: 1 connection (or 2 if the first request raced the handshake),
`reqs` up to 40. `1s`: in between: most requests reuse a connection, a minority (0-30%, run-to-run variable because it is a race) land on a fresh one; some
RSTs may appear in the capture. `errors.reset` is 0-2 in every case because of the single retry; if you see more, the retry also raced.

**Break it.** Remove the safety net by speaking to the server without a retrying client. Run this with T = `3s` (restart with `start_idle 3s`):

```sh
bash -c '
exec 3<>/dev/tcp/127.0.0.1/8095
req="GET / HTTP/1.1\r\nHost: x\r\n\r\n"
printf "$req" >&3
read -t 2 -r line <&3; echo "first:  $line"
while read -t 1 -r l <&3; do :; done          # drain the rest of the first response (about 1 s)
sleep 4                                       # idle longer than the server timeout
printf "$req" >&3 || echo "write failed"
read -t 2 -r line <&3 && echo "second: $line" || echo "second: no response (connection closed under us)"
'
```
Expected: `first: HTTP/1.1 200 OK`, then the second request gets no response (EOF or reset). That is the
user-visible 502 when a proxy does this without a retry. Now fix it: set the **client** idle expiry below the server's
(for `sdm load` there is no flag; for your own pool, expire idle connections after 2 s against a 3 s server timeout) and re-run Lab 2's traffic.

**Reflection.**

1. Why can the race occur even when the client's idle timeout is slightly shorter than the server's?
2. Which retries are safe after a reset on a reused connection, and which are not?
3. Write the ordering of idle timeouts for CDN, load balancer, application server and database proxy, from smallest to largest.

**Cleanup.**

```sh
docker rm -f sdm-idle; docker compose -f $REPO/infra/compose/nginx.yml down -v
```

---

## Lab 6: DNS: TTL countdown, negative caching and a cutover timeline

**Goal.** Observe caching, TTLs and negative caching on a resolver you control, then measure worst-case staleness of
a DNS cutover and a failure of the authoritative server.

**Prerequisites / setup.** Two CoreDNS containers on a private network: an authority and a caching recursive resolver
that forwards `example.test` to it. (All names are under the reserved `.test` TLD.)

```sh
mkdir -p /tmp/sdm-m01/dns && cd /tmp/sdm-m01/dns
cat > example.test.zone <<'EOF'
$ORIGIN example.test.
$TTL 60
@    IN SOA ns1.example.test. admin.example.test. ( 1 60 30 3600 30 )
     IN NS  ns1.example.test.
ns1  IN A   172.29.0.10
www  IN A   192.0.2.10
EOF
cat > Corefile.auth <<'EOF'
example.test:53 {
    file /zone/example.test.zone { reload 1s }
    log
}
EOF
cat > Corefile.rec <<'EOF'
.:53 {
    forward example.test 172.29.0.10:53
    cache 3600
    log
}
EOF
docker network create --subnet 172.29.0.0/24 sdm-dnslab
docker run -d --name dns-auth --network sdm-dnslab --ip 172.29.0.10 -v /tmp/sdm-m01/dns:/zone:ro \
  coredns/coredns:1.11.1 -conf /zone/Corefile.auth
docker run -d --name dns-rec --network sdm-dnslab --ip 172.29.0.11 -p 5353:53/udp -p 5353:53/tcp \
  -v /tmp/sdm-m01/dns:/zone:ro coredns/coredns:1.11.1 -conf /zone/Corefile.rec
dig @127.0.0.1 -p 5353 www.example.test +noall +answer
```
The SOA fields are serial, refresh, retry, expire, minimum; the negative-caching TTL is `min(SOA TTL, minimum)` = 30 s. The `file`
plugin reloads only when the serial changes, so **bump the serial** on every edit. If your CoreDNS version rejects a Corefile directive, consult its
`file`/`forward`/`cache` plugin docs; the experiment is what matters.

**Tasks.**

1. TTL countdown: run `dig @127.0.0.1 -p 5353 www.example.test +noall +answer` every 10 s for a minute. The TTL column should
   fall from about 60 toward 0 and then reset to 60 (re-fetched). Count lines in `docker logs dns-auth` for `www`: one per TTL expiry, not one per query.
2. Negative caching: query `new.example.test` (NXDOMAIN). Add `new IN A 192.0.2.30` to the zone, bump the serial to 2, wait 2 s, and query again
   immediately and every 5 s. Record how long the resolver keeps answering NXDOMAIN.
3. Cutover timeline: run this loop in one terminal for 150 s while, at about t = 20 s, you change `www` to `192.0.2.20` (serial 3):
   ```sh
   for i in $(seq 1 75); do printf '%s ' "$(date +%T)"; dig @127.0.0.1 -p 5353 www.example.test +short; sleep 2; done
   ```
   Record the change time `t0` and the last time the old address was served. Staleness = last-old minus `t0`.
4. TTL vs load: set `$TTL 5` (serial 4) and repeat task 1 for 60 s at one query per second; count authority log lines for `www`.
5. Pre-lowering procedure: with `$TTL 3600` (serial 5) in effect at t = 0, work out on paper the earliest safe cutover time if you want
   staleness at most 60 s, and the staleness if you cut over after only 10 minutes.

**What to measure.** TTL seen per query, authority queries per minute, negative-cache duration, cutover staleness.

**Expected observations.** Task 1: TTL counts down from 60. Task 2: NXDOMAIN persists up to **30 s** after the record exists (SOA minimum), never longer
(allow +/- 5 s for the 5 s sampling). Task 3: staleness is between 0 and **60 s** (worst case equals the old TTL, average about 30 s when the cache
entry's age is uniform), plus up to 1-3 s file-reload and sampling slack. Task 4: about 10-12 authority queries per minute at TTL 5 versus 1
at TTL 60 (a 10-12x load factor, as `1/TTL` predicts). Task 5: lower to 60 s at least **3600 s** before the change; after 10 minutes the worst case is still
50 minutes.

**Break it.** Kill the authority while the resolver is warm:

```sh
docker stop dns-auth
for i in $(seq 1 40); do printf '%s ' "$(date +%T)"; dig @127.0.0.1 -p 5353 www.example.test +noall +answer +comments | grep -E 'status|IN A' | tr '\n' ' '; echo; sleep 3; done
```
Expected: answers keep coming from cache until the TTL (at most 60 s) lapses, then `status: SERVFAIL` and slow queries (the resolver waits on its forward
timeout). Restart with `docker start dns-auth` and measure recovery. Which of your service's flows would fail first, and at what second?

**Reflection.**

1. Why can you not shorten staleness after the fact, only before?
2. How would pooled connections and an application-level DNS cache change the Task 3 timeline?
3. When is a 30-60 s TTL with health-checked records not good enough, and what replaces it?

**Cleanup.**

```sh
docker rm -f dns-auth dns-rec; docker network rm sdm-dnslab; rm -rf /tmp/sdm-m01/dns
```

---

## Lab 7: A CDN in a box: hit ratio, cache keys, coalescing and stale-if-error

**Goal.** Build an edge cache with nginx in front of a slow origin and measure what the README claims: hit ratio is
`1 - origin/total`, cache-key fragmentation destroys it, TTL trades freshness for offload, request coalescing collapses
stampedes, and `stale-if-error` shields origin outages.

**Prerequisites / setup.** The origin is `backend1` from the nginx stack (the nginx LB there is unused here).

```sh
docker compose -f $REPO/infra/compose/nginx.yml up -d --build
sdm util wait-http http://localhost:9111/health --timeout 90s
curl -s -X POST localhost:9111/__admin/config \
  -d '{"latency_ms":{"dist":"const","mean":20},"max_concurrent":8,"queue_len":16}'
curl -s "localhost:9111/work?ms=20&a=1" ; curl -s "localhost:9111/work?ms=20&a=2"   # extra query parameters must be accepted
```
Edge configuration template (two virtual servers, one per cache-key policy, separate cache zones):

```sh
cat > /tmp/sdm-m01/edge.conf.tpl <<'EOF'
events { worker_connections 4096; }
http {
  upstream origin { server sdm-nginx-backend1:9000; keepalive 32; }
  proxy_cache_path /var/cache/nginx/raw  keys_zone=raw:20m  max_size=200m use_temp_path=off;
  proxy_cache_path /var/cache/nginx/norm keys_zone=norm:20m max_size=200m use_temp_path=off;
  log_format c '$status $upstream_cache_status $request_uri';
  access_log /dev/null;
  server {                                   # policy A: raw URI is the key (fragmentation-prone)
    listen 8101;
    location / {
      proxy_cache raw;  proxy_cache_key $scheme$host$request_uri;
      proxy_cache_valid 200 __TTL__;  __LOCK__
      proxy_cache_use_stale error timeout http_500 http_502 http_503 updating;
      proxy_http_version 1.1; proxy_set_header Connection "";
      add_header X-Cache $upstream_cache_status always;
      proxy_pass http://origin;
    }
  }
  server {                                   # policy B: only the parameter 'a' is in the key (allowlist)
    listen 8102;
    location / {
      proxy_cache norm; proxy_cache_key $scheme$host$uri?a=$arg_a;
      proxy_cache_valid 200 __TTL__;  __LOCK__
      proxy_cache_use_stale error timeout http_500 http_502 http_503 updating;
      proxy_http_version 1.1; proxy_set_header Connection "";
      add_header X-Cache $upstream_cache_status always;
      proxy_pass http://origin;
    }
  }
}
EOF
start_edge() {   # usage: start_edge 30s "proxy_cache_lock on;"   (second argument optional)
  docker rm -f sdm-edge >/dev/null 2>&1
  sed -e "s/__TTL__/$1/g" -e "s/__LOCK__/$2/g" /tmp/sdm-m01/edge.conf.tpl > /tmp/sdm-m01/edge.conf
  docker run -d --name sdm-edge --network sdm-nginx_default -p 8101:8101 -p 8102:8102 \
    -v /tmp/sdm-m01/edge.conf:/etc/nginx/nginx.conf:ro nginx:1.27 >/dev/null
  sleep 1
}
origin_served() { curl -s localhost:9111/__admin/stats; }
```
Workload (quick path, 60,000 requests over a keyspace of 10,000 Zipf(1.1) articles; seed 7):

```sh
cd /tmp/sdm-m01
sdm gen keys --keyspace 10000 --dist zipf:1.1 --read-ratio 1.0 --count 60000 --seed 7 --no-header --out keys.csv
cut -d, -f3 keys.csv | awk '{printf "/work?ms=20&a=%s\n", $1}' > paths-clean.txt
awk 'BEGIN{srand(11)} {printf "%s&utm_source=r%d\n", $0, int(rand()*1000000)}' paths-clean.txt > paths-frag.txt
```
Full path (cache-sizing study with the simulator only; generators stream, so memory is constant): regenerate with `--keyspace 1000000 --count 20m`
(a trace of roughly 400-600 MB on disk) or `--count 100m` (about 2-3 GB), and run `sdm sim cache` on it with a sweep from 1,000 to 1,000,000 entries.
The edge run itself stays at 60,000 requests; the nginx/origin experiments do not scale with trace size.

**Tasks.**

1. Predict the upper bound. With 60,000 requests the expected number of distinct keys is about 6,000, so even an infinite cache with infinite TTL
   gives hit ratio `1 - 6000/60000` = **90%**. (Compute it from your own `keys.csv`: `sort -u` on the key column.) With TTL T the bound drops
   because hot keys are re-fetched once per T.
2. Fragmentation. `start_edge 30s`. Drive the fragmented paths at both servers, using the origin stats delta to compute hit ratio:
   ```sh
   s0=$(origin_served)
   sdm load http --url http://localhost:8101 --path-file paths-frag.txt --rps 1000 --duration 60s --warmup 0s --report json --out raw-frag.json
   s1=$(origin_served); echo "$s0"; echo "$s1"
   ```
   Repeat on port 8102 with `paths-frag.txt` (normalizing policy removes `utm_source`) and with `paths-clean.txt`. Restart the edge (`start_edge 30s`)
   between runs so each starts cold. Hit ratio = `1 - (served_after - served_before) / completed`.
3. TTL curve. Run policy B on `paths-clean.txt` with TTL `1s`, `10s`, `30s`, `300s`. Plot or tabulate hit ratio vs TTL.
4. Coalescing. Build a one-line path file `printf '/work?ms=200&a=hot\n' > one.txt`. Cold edge, then 500 rps for 5 s against 8102
   with `start_edge 30s ""` (no lock) and `start_edge 30s "proxy_cache_lock on;"` (lock on). Count origin requests for the single key.
5. `stale-if-error`. With `start_edge 5s ""`, warm 200 distinct keys, wait 6 s so they are stale, then fail the origin:
   ```sh
   curl -s -X POST localhost:9111/__admin/config -d '{"error_rate":1.0}'
   sdm load http --url http://localhost:8102 --path-file paths-clean.txt --rps 200 --duration 10s --report json
   ```
   Look at `status_counts`. Restore with `{"error_rate":0}`.
6. (Simulator, no Docker) Use the same trace to predict capacity needs: `sdm sim cache --policy lru --capacity 1000 --trace keys.csv --sweep "100,1000,10000"`.

**What to measure.** Hit ratio per configuration, origin requests (delta of `served` plus `rejected` in `/__admin/stats`),
`status_counts`, `latency_ms.p50/p99`, origin `rejected`.

**Expected observations.** (hit ratios depend on sample randomness; ranges are +/- 5 points)

| Configuration | Predicted hit ratio | Reasoning |
|---|---|---|
| A (raw key), fragmented paths | **0-3%** | every request has a unique `utm_source`, keys almost never repeat |
| B (normalized), fragmented paths | same as B clean | `utm_source` is outside the key |
| B, clean, TTL 300 s | **86-92%** | bounded by distinct keys (about 90% for this trace); the run is shorter than the TTL |
| B, clean, TTL 30 s | **80-90%** | about 86% by a window model |
| B, clean, TTL 10 s | **72-84%** | about 78% |
| B, clean, TTL 1 s | **54-66%** | about 60% |

Origin load: policy A offers about 1,000 rps to the origin (capacity 8 / 0.020 s = 400 rps, plus a queue of 16), so most requests fail
with 503 (`status_counts` shows 503 as the majority) unless stale is served; policy B offers about 100-200 rps. Coalescing: no lock sends about
`500 rps x 0.2 s` = **80-120** requests to the origin before the first response lands; with the lock, **1-2**.
`stale-if-error`: warm keys return 200 (stale) while cold keys return 500; the 5xx share equals the fraction of requests for keys not in the 200 warmed.
`sim cache`: LRU at capacity 1,000 (10% of the keyspace) gives about **70-84%** (perfect-frequency upper bound 84%), capacity 100 about 55-65% (bound 65%),
capacity 10,000 above 95%.

**Break it.** Purge everything under load (a "deploy step" gone wrong). Start `start_edge 300s`, run `sdm load` against port 8102 with `paths-clean.txt` at 1,000 rps for
120 s, and at t = 60 s run `start_edge 300s` again from another terminal (the container is replaced, so the cache is empty; expect a few seconds of connection errors while it restarts).
Record origin `rejected` and the 503 share in the 5 seconds after the purge, then repeat with the lock enabled (`start_edge 300s "proxy_cache_lock on;"`).
Prediction: right after the purge the hot keys all miss at once, so the origin (400 rps capacity) rejects most of the first-second misses; the lock reduces origin attempts per key to 1 but
the origin still has to serve about 4,000 distinct keys at 400 rps, which takes about 10 s.
Explain what shield and coalescing would do in a multi-PoP CDN (README 9.3-9.4).

**Reflection.**

1. Why does going from 90% to 99% hit ratio matter much more than going from 40% to 49%?
2. Which of your three key policies would you ship, and what would make an allowlist the wrong choice?
3. What would `Vary: Cookie` do to Task 2's results?

**Cleanup.**

```sh
docker rm -f sdm-edge; docker compose -f $REPO/infra/compose/nginx.yml down -v
```

---

## Lab 8: Connection-pool sizing with Little's law

**Goal.** Verify `N = lambda x W`, and see that an undersized pool shows up as dropped work rather than latency in an
open-loop test, and that "pool = Little's number" still loses about 10% to burstiness (Erlang B).

**Prerequisites / setup.** `--concurrency C` in `sdm load` plays the role of the pool size: at most C requests in flight; excess scheduled
requests are counted as `dropped_client`.

```sh
docker compose -f $REPO/infra/compose/nginx.yml up -d --build
sdm util wait-http http://localhost:9111/health --timeout 90s
curl -s -X POST localhost:9111/__admin/config -d '{"latency_ms":{"dist":"const","mean":25}}'
```
Prediction: offered 2,000 rps x 25 ms = `a` = **50** connections busy on average. If an arrival finding all C connections busy is dropped (as here), the
dropped fraction is the Erlang B loss `B(C, a=50)`: C=25: 52%; C=30: 42%; C=40: 25%; C=50: 10.5%; C=60: 2.2%; C=75: 0.02%; C=100: about 0.

**Tasks.**

1. For C in `25, 30, 40, 50, 60, 75, 100` run
   ```sh
   sdm load http --url http://localhost:9111/ --rps 2000 --duration 30s --warmup 5s --concurrency $C \
     --report json --out /tmp/sdm-m01/lab8-C$C.json
   ```
   Check one request first: `curl -s -o /dev/null -w '%{time_total}\n' localhost:9111/` should print about 0.025-0.03.
2. For each run compute `dropped_client / (sent + dropped_client)` and compare with the Erlang B column above.
3. Switch the service time to exponential with the same mean and rerun C = 50 and C = 60:
   `curl -s -X POST localhost:9111/__admin/config -d '{"latency_ms":{"dist":"exp","mean":25}}'`. Erlang B is insensitive to the service
   distribution; check that.
4. Cross-check with the simulator: `sdm sim queue --arrival-rate 2000 --service-rate 40 --servers 50 --queue-limit 0 --duration 60s`
   (`--queue-limit 0` meaning no waiting room; if your build counts K as total system capacity use `--queue-limit 50`). Compare its drop rate
   with the 10.5% above.
5. Pool x instances. The backend sees `pool_size x instances` connections. Compute for 30 app instances with pool 100, and for the same traffic with a pool of 10 per instance
   (is 300 connections enough for 2,000 rps at 25 ms? What is the average busy count per instance?).

**What to measure.** `achieved_rps`, `dropped_client`, `latency_ms.p50/p99`, `errors`.

**Expected observations.** (hardware-dependent at the margins) `achieved_rps` is approximately `2000 x (1 - B)`: about 960, 1,150, 1,500, 1,790, 1,960, 2,000, 2,000 for the C values above (allow 5%
because real service time is 25 ms plus overhead, which raises `a` slightly and every loss figure with it). **Latency stays flat at about
25-27 ms in every cell**, including the badly undersized ones: the open-loop generator converts the missing connections into drops, not delay. p99 rises only slightly at C = 50 and 60.
Task 3: the drop fractions at the same C are within about 1-2 points of the constant-service-time run. Task 5: 30 x 100 = 3,000 backend connections, but average busy is only 50 in total;
a pool of 10 per instance holds 300 slots for 50 average busy (about 1.7 busy per instance), which is ample; per-instance Erlang B at `a = 1.67` and C = 10 is below 0.01%.

**Break it.** Make the backend the constraint:

```sh
curl -s -X POST localhost:9111/__admin/config -d '{"latency_ms":{"dist":"const","mean":25},"max_concurrent":20,"queue_len":10}'
sdm load http --url http://localhost:9111/ --rps 2000 --duration 20s --warmup 3s --concurrency 100 --report json
```
Capacity is `20 / 0.025 = 800` rps plus a short queue, so about **55-62%** of requests should be rejected 503 (`status_counts`), with the successful ones'
p99 near `25 ms + queue wait` of at most `10/800 s` = about 12 ms extra. Now raise `--concurrency` to 1,000 and observe that the larger client pool changes only where the work is
rejected, not whether. Then lower the backend limit to 5 and watch `ok_2xx` fall to about 200 rps.

**Reflection.**

1. Why is "pool = lambda x W" not enough, and what rule of thumb do you use instead?
2. What does an *unbounded* wait for a pool slot do to p99 when the backend slows from 25 ms to 250 ms?
3. Why is the backend's `max_concurrent` more important than any client's pool size?

**Cleanup.**

```sh
docker compose -f $REPO/infra/compose/nginx.yml down -v
```

---

## Lab 9: Reconnect storm: synchronized herd versus jittered arrivals

**Goal.** Show that the same number of reconnects causes an outage when they arrive together and nothing when spread out, and quantify the spread
needed.

**Prerequisites / setup.** The backend stands in for a gateway tier that can finish a limited number of handshakes per second. Each load request with
`--keepalive off` stands in for one client reconnecting.

```sh
docker compose -f $REPO/infra/compose/nginx.yml up -d --build
sdm util wait-http http://localhost:9111/health --timeout 90s
curl -s -X POST localhost:9111/__admin/config \
  -d '{"latency_ms":{"dist":"const","mean":20},"max_concurrent":50,"queue_len":100}'
```
Capacity: 50 / 0.020 s = **2,500** handshakes/s. Both profiles deliver the same total, 10,000 reconnects (triangle areas: `2 s x 10,000 / 2` = 10,000 and
`30 s x 667 / 2` = 10,005). Data volume: 10,000 requests per run (quick path); the full path scales both profiles 5x
(peak 50,000 rps; run the load generator in a container with a widened port range, Lab 3, because TIME_WAIT is consumed by the client).

**Tasks.**

1. Herd:
   ```sh
   sdm load http --url http://localhost:9111/ --rps-profile "0s:0,1s:10000,2s:0" --duration 4s --concurrency 5000 \
     --keepalive off --timeout 5s --report json --out /tmp/sdm-m01/lab9-herd.json
   ```
2. Jittered (full jitter spreads arrivals uniformly over a window; a triangle is a reasonable stand-in):
   ```sh
   sdm load http --url http://localhost:9111/ --rps-profile "0s:0,15s:667,30s:0" --duration 32s --concurrency 5000 \
     --keepalive off --timeout 5s --report json --out /tmp/sdm-m01/lab9-jitter.json
   ```
3. Compute for each run the share of reconnects that failed (`1 - ok_2xx/(sent+dropped_client)`), the peak per-second rejected count (use `--interval 1s` and read the per-interval series, or
   `sdm util tail-lat --window 1s`), and p99 of successful requests.
4. Find the shortest triangle width W (seconds) that gives under 1% failure by trying `"0s:0,{W/2}s:{20000/W},{W}s:0"` for W = 4, 8, 16 (the peak is `2 x 10000 / W`).
5. Model it: peak rate vs capacity. Herd peak is 4x capacity; the jittered peak is 0.27x. State the minimum W for which the *peak* is below capacity.

**What to measure.** Failure share, rejected per second, p99, time to drain (the last second with any 2xx after the load ends).

**Expected observations.** (hardware-dependent) Herd: the service absorbs about `2,500 x 2 s` plus its queue of 100, roughly **4,500-5,000** requests served, so about **45-60%** of reconnects get 503
(or time out): the rate exceeds 2,500/s for 1.5 s with an average excess of 3,750/s, about 5,600 excess requests, of which the queue holds only 100. p99 of the successes includes queue wait (tens of ms). Jittered: **0-1%** failures, p99 about 20-30 ms. Task 4: W = 8 s has peak 2,500 rps, right at capacity (expect 0-5% failures),
W = 16 s peak 1,250 rps (below 1%). The minimum W with peak <= capacity is `2 x 10000 / 2500` = **8 s**; with margin choose 12-16 s.

**Break it.** Add a retry storm. After the herd run, about 5,000 requests failed (read `status_counts`). Model one synchronized retry wave of those 5,000 as a triangle of area 5,000 landing
1 s later: `--rps-profile "0s:0,1s:0,2s:5000,3s:0" --duration 4s` (peak 5,000 rps is 2x capacity; the rate exceeds capacity for 1 s with an average excess of 1,250/s, so expect **20-30%** of
the retries to fail again, i.e. a second wave of about 1,000-1,500). Then spread the same 5,000 retries over 16 s (`"0s:0,8s:625,16s:0" --duration 17s`) and observe about 0% failures. This is the argument for
full-jitter backoff (README 12.4).

**Reflection.**

1. For 2,000,000 WebSocket clients and 25,000 handshakes/s capacity, what is the minimum reconnect window? What if each handshake costs 3x more CPU after a TLS change?
2. How does a load balancer's connection draining on deploy change the herd size?
3. Which parts of a reconnect cannot be spread (resume tokens, auth lookups), and what does that imply for sizing?

**Cleanup.**

```sh
docker compose -f $REPO/infra/compose/nginx.yml down -v
```

---

## Lab 10: A proxy in the path: timeouts, retries and zombie work

**Goal.** Observe how an L7 proxy's retry and timeout settings change what the client sees and what the backends do. Read the nginx config in `infra/nginx/nginx.conf`
first: `proxy_connect_timeout 2s`, `proxy_read_timeout 10s`, `proxy_next_upstream error timeout http_502 http_503`, `proxy_next_upstream_tries 2`, `max_fails=3 fail_timeout=5s`.

**Prerequisites / setup.**

```sh
docker compose -f $REPO/infra/compose/nginx.yml up -d --build
sdm util wait-http http://localhost:8081/health --timeout 90s
stats() { for p in 9111 9112 9113 9114; do printf '%s ' $p; curl -s localhost:$p/__admin/stats; echo; done; }
cfg() { for p in 9111 9112 9113 9114; do curl -s -X POST localhost:$p/__admin/config -d "$1" >/dev/null; done; }
```

**Tasks.**

1. Baseline: `sdm load http --url http://localhost:8081/ --rps 200 --duration 20s --warmup 3s --report json`. Read `X-Backend` and `X-Upstream` with
   `curl -si localhost:8081/ | grep -i '^x-'`. Backend `served` should sum to about 200 x 23 s = 4,600 and each be about 25%.
2. One bad backend: `curl -s -X POST localhost:9111/__admin/config -d '{"fail_mode":"reset"}'`, same load. Predict: the client sees about 0 errors (retried to another backend), and
   backend1 receives only a handful of attempts: after 3 failures nginx marks it unavailable for 5 s (`max_fails=3 fail_timeout=5s`), probes again, and so on. Compare backend1's
   `served`/attempts with the others'.
3. All backends bad: `cfg '{"fail_mode":"reset"}'`. Predict: after about 12 failures every upstream is marked down and nginx answers 502 *immediately* with no upstream attempt
   (`no live upstreams` in `docker logs sdm-nginx`). Measure `status_counts` and total backend attempts versus client requests.
4. Overload retries: `cfg '{"fail_mode":"none","latency_ms":{"dist":"const","mean":100},"max_concurrent":1,"queue_len":0}'` (each backend capacity 10 rps), offered 100 rps for 20 s.
   Compute attempts-per-client-request = (sum of `served` + `rejected` over the four backends) / client requests. Bound: at most 2 (`next_upstream_tries 2`).
5. Zombie work. Runtime config does not survive a restart, so reset the backends (`docker compose -f $REPO/infra/compose/nginx.yml restart backend1 backend2 backend3 backend4`), then run a
   second nginx with passive health checks turned off so that every request is attempted (otherwise `max_fails` marks all backends down within seconds and nginx answers 502 without trying):
   ```sh
   sed 's/max_fails=3/max_fails=0/' $REPO/infra/nginx/nginx.conf > /tmp/sdm-m01/nginx-nomaxfails.conf
   docker run -d --name sdm-nginx2 --network sdm-nginx_default -p 8085:8081 \
     -v /tmp/sdm-m01/nginx-nomaxfails.conf:/etc/nginx/nginx.conf:ro nginx:1.27
   cfg '{"latency_ms":{"dist":"const","mean":12000}}'
   sdm load http --url http://localhost:8085/ --rps 2 --duration 30s --timeout 25s --report json
   stats
   ```
   nginx's read timeout (10 s) fires before the backend finishes (12 s).

**What to measure.** Client `status_counts`, `latency_ms.p50/p99`, per-backend `served`, `rejected`, `in_flight`, attempts per client request.

**Expected observations.** (hardware-dependent) Task 1: even split within 5%. Task 2: 0-1% client errors; backend1 attempts fall to about `3 per 5 s` plus probe traffic. Task 3: 502s
approaching 100% after about the first second; backend attempts tiny relative to client requests (fail-fast, by `max_fails`). Task 4: attempts per request between **1.0 and 2.0**, never more than 2 (closer to 1.0 when `max_fails` has marked backends down and nginx fails fast);
the four backends can serve at most 40 of the 100 offered rps, so the client-visible failure share is at least **60%**, typically 60-75%. Task 5 (on port 8085): each request takes `2 x 10 s` = about **20 s** to fail (first attempt times out, `timeout` is in `proxy_next_upstream`, the second
also times out), the status is 504, and the backends **complete** every 12 s job anyway: in-flight counts hover around `rps x 2 attempts x 12 s` = 48 across the four backends,
all work for a client that is gone after 20 s (and one that never saw a response).

**Break it.** Make the retries safe-looking but wrong: for a POST, nginx does not retry non-idempotent requests by default after the request has been sent (a request is only passed on if it
has not yet been sent to a backend, or `non_idempotent` is set). Verify with `sdm load http --method POST --body-file <file>` and `fail_mode: "reset"` on one backend: client errors should now be nonzero for POST but zero for GET. (Describe your observation precisely: some
failures occur before the request is written and are retried regardless.) Then argue what idempotency keys would add.

**Reflection.**

1. Draw the timeout ordering for client, nginx, app and database that avoids zombie work and retry amplification. Which values in this stack violate it?
2. With two layers each allowed 3 attempts, how many attempts does the database see per user request?
3. Why does `max_fails` protect the backends but hurt availability when all backends are marked down?

**Cleanup.**

```sh
docker rm -f sdm-nginx2 2>/dev/null
docker compose -f $REPO/infra/compose/nginx.yml down -v
```

---

## Cross-lab summary table (fill in as you go)

| Lab | Prediction | Measured | Gap explained? |
|---|---|---|---|
| 1 | connect ~ 1 RTT; frozen process still completes handshake | | |
| 2 | off/on gap = handshake cost | | |
| 3 | ceiling = 1000 / 60 = 16.7 conn/s | | |
| 4 | +40 ms for split writes | | |
| 5 | `reqs=1` for T = 500 ms | | |
| 6 | staleness <= old TTL (60 s) | | |
| 7 | fragmented key ~ 0% hit | | |
| 8 | drop = ErlangB(C, 50) | | |
| 9 | herd fails 40-60%, jitter < 1% | | |
| 10 | attempts per request <= 2 | | |

## Tool requests

Capabilities these labs wanted and could only approximate. Do not assume they exist.

1. `sdm backend`: a response-size parameter (for example `GET /bytes?n=N`) so slow-start and window-limited transfer labs can use real payloads.
2. `sdm backend`: configurable response headers (`Cache-Control`, `ETag`, `Vary`, `Set-Cookie`) and conditional-GET (`304`) support, so CDN labs can test header-driven caching, not only
   nginx `proxy_cache_valid`.
3. `sdm backend`: a configurable keep-alive idle timeout and max requests per connection (Lab 5 uses nginx for this).
4. `sdm proxy`: latency applied to the TCP handshake (SYN/SYN-ACK emulation) and packet-level loss (the contract's `drop_rate` closes connections; it is not packet loss), so Mathis-style throughput
   and handshake-cost labs are faithful.
5. `sdm load`: a connection-holding mode (open N connections, send a heartbeat every X seconds, count disconnects) and an SSE/WebSocket client, for the real-time delivery sections.
6. `sdm load http`: fractional `--rps` values (for example 0.5) and a `--max-conn-age` option, for idle-timeout and connection-skew labs.
7. `sdm load http`: a per-request `--resolve HOST:PORT:ADDR` override and DNS timing, for DNS-cutover labs without a separate resolver.
