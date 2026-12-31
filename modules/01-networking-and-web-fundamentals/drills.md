# Module 01 drills: networking and web fundamentals

Eighteen drills in four kinds: **E** (estimation), **R** (reasoning), **F** (failure walkthrough), **D** (diagram from memory).
Do each on paper first, with units and stated assumptions, then open the answer. Every calculation below was recomputed; if your
answer differs by more than rounding, find your error before moving on.

Constants used unless a drill says otherwise: MSS 1,460 bytes, initial congestion window 10 segments, light in fiber about 5 microseconds per km one way,
TIME_WAIT 60 s, Linux default ephemeral range 32768-60999 (28,232 ports).

| Drill | Kind | Topic |
|---|---|---|
| 1 | E | RTT counting for fresh and reused connections |
| 2 | E | Slow start: round trips for a payload |
| 3 | E | Bandwidth-delay product and window limits |
| 4 | E | Packet loss and the Mathis bound |
| 5 | E | Ephemeral ports and the new-connection ceiling |
| 6 | E | Little's law and pool sizing |
| 7 | E | DNS TTL and cutover timeline |
| 8 | E | DNS failover time |
| 9 | E | CDN hit ratio and origin load; shield arithmetic |
| 10 | E | News-site traffic estimate |
| 11 | E | TLS handshake CPU |
| 12 | E | Nagle plus delayed ACK throughput |
| 13 | E | Reconnect storm sizing |
| 14 | F | Idle-timeout mismatch |
| 15 | F | Retry amplification across layers |
| 16 | F | Purge-all and the stampede |
| 17 | R | MTU, tunnels and a PMTU black hole |
| 18 | D | Three diagrams to redraw from memory |

---

## Drill 1 (E): count the round trips

A reader in Sydney is 150 ms RTT from the origin. Ignoring DNS, server think time and transmission time, how long until the first byte of the
response for: (a) HTTPS with TLS 1.3 on a fresh TCP connection, (b) HTTPS with TLS 1.2, fresh, (c) either, on a reused connection, (d) HTTP/3 fresh, (e) HTTP/3 with 0-RTT resumption?
Then the same request served from a CDN PoP at 20 ms RTT on a fresh TLS 1.3 connection.

<details><summary>Answer</summary>

Count round trips to first response byte (README 2.1):

| Case | RTTs | Time at 150 ms |
|---|---|---|
| (a) TCP (1) + TLS 1.3 (1) + request/response (1) | 3 | **450 ms** |
| (b) TCP (1) + TLS 1.2 (2) + request/response (1) | 4 | **600 ms** |
| (c) reused connection | 1 | **150 ms** |
| (d) QUIC combined handshake (1) + request (1) | 2 | **300 ms** |
| (e) 0-RTT resumed QUIC (request in the first flight) | 1 | **150 ms** |

At a 20 ms PoP with a fresh TLS 1.3 connection: 3 x 20 = **60 ms**, and the PoP-to-origin leg (if the object is a hit there is none) uses a warm
connection pool. So terminating close to the reader cuts 450 ms to 60 ms (7.5x) before any caching, and a hit avoids the 150 ms origin round trip
entirely. Assumptions: no packet loss, first flight fits in the initial window, DNS answered from a warm resolver.
</details>

---

## Drill 2 (E): slow start

With IW10, MSS 1,460, no loss and no window limit, how many round trips of data transfer does a 300 KB response take (ignoring the handshake), and what is the time to last byte on a fresh
TLS 1.3 connection at 80 ms RTT? What about a 2 MB response? What if the connection was reused and its congestion window had grown beyond 206 segments?

<details><summary>Answer</summary>

Segments for 300,000 bytes: `ceil(300000 / 1460) = 206` (205.5 rounds up). Data sent after k round trips of slow start is `10 x (2^k - 1)` segments:
k = 4 gives 150 (<206), k = 5 gives 310 (>= 206). So **5 RTTs** of data transfer. The request's own round trip is the first of them (the first flight arrives one RTT after the request is sent).

Time to last byte on a fresh connection: TCP handshake 1 + TLS 1.3 handshake 1 + 5 data rounds = **7 RTT = 560 ms** at 80 ms.

2 MB: `ceil(2,000,000 / 1,460) = 1,370` segments. k = 7 gives 1,270 (<1,370); k = 8 gives 2,550. So **8 rounds**; fresh total 2 + 8 = 10 RTT = **800 ms**.

Reused connection with a warm window (>= 206 segments): the entire 300 KB can be sent in one flight, so **1 RTT = 80 ms**. But if the connection sat idle for longer than about one RTO and
`tcp_slow_start_after_idle=1` (the default), the window resets and you pay the full 5 rounds again (400 ms): a pooled connection is not necessarily a warm one. Real transfers add
delayed-ACK and pacing effects; use the number for prediction, then measure.
</details>

---

## Drill 3 (E): bandwidth-delay product

(a) What is the BDP for a 10 Gbps path with 40 ms RTT? (b) What is the maximum throughput of a single TCP connection with a 65,535-byte window on that path? (c) With a 4 MiB window?
(d) What window does one connection need to fill the link?

<details><summary>Answer</summary>

(a) `BDP = 10e9 bit/s x 0.040 s / 8 = 50,000,000 bytes = 50 MB`.

(b) `window / RTT = 65,535 x 8 / 0.040 = 13.1 Mbps`: 0.13% of the link, whatever its capacity.

(c) `4,194,304 x 8 / 0.040 = 838.9 Mbps`: 8.4% of the link.

(d) **50 MB** of window on both ends (send and receive buffers), plus a congestion controller that can grow `cwnd` that far without loss. In practice you use several parallel connections
(the multipart/Range transfer pattern), raise buffer maxima, use BBR, or move the source closer. Note that setting `SO_RCVBUF` explicitly disables Linux autotuning for that socket.
</details>

---

## Drill 4 (E): loss and the Mathis bound

Using `throughput <= (MSS / RTT) x (1.22 / sqrt(p))` with MSS 1,460 B and RTT 50 ms: what is the per-connection ceiling at (a) p = 0.1% and (b) p = 1%?
(c) What loss rate would a single Reno-like connection need to reach 1 Gbps? (d) What does that tell you about how to move bulk data over a long path?

<details><summary>Answer</summary>

`MSS/RTT = 1,460 x 8 / 0.05 = 233,600 bit/s`.

(a) p = 0.001: `1.22 / sqrt(0.001) = 38.58`, so `233,600 x 38.58` = **9.0 Mbps**.
(b) p = 0.01: `1.22 / 0.1 = 12.2`, so **2.85 Mbps**. Ten times the loss costs a factor `sqrt(10) = 3.16`.
(c) Solve `1.22 / sqrt(p) = 1e9 / 233,600 = 4,281`: `sqrt(p) = 2.85e-4`, so `p = 8.1e-8`, about **one loss in 12 million packets**, which is better than most real paths deliver.
(d) A single loss-based flow cannot fill a long fat pipe; use many parallel flows (each flow's ceiling adds), a congestion controller not driven by loss (BBR), or shorten the RTT (CDN, regional cache).
The model is for Reno-like control and is an order-of-magnitude tool; CUBIC does somewhat better.
</details>

---

## Drill 5 (E): the new-connection ceiling

A service on one host calls an internal API at one VIP (one destination IP and port), opening a new connection per request, with the client closing first. (a) What is the sustained
connection rate ceiling with the default port range? (b) With the range widened to 1024-65535? (c) With four backend VIPs behind four different addresses, default range? (d) The service needs
3,000 new connections/s. How many distinct destinations (default range) or what range (single destination) do you need? (e) What is the right fix?

<details><summary>Answer</summary>

(a) 28,232 ports / 60 s = **470 connections/s** (28,232 / 60 = 470.5).
(b) 64,512 ports (1024-65535) / 60 = **1,075/s**.
(c) Ports are per destination `(ip, port)`: 4 x 28,232 / 60 = **1,882/s**.
(d) At 3,000/s the ports held in TIME_WAIT are 3,000 x 60 = **180,000**. Default range: 180,000 / 28,232 = 6.4, so **7 destinations**. Single destination: even the widened 64,512 gives only 1,075/s, so
you cannot fit it in one destination at any range; three destinations with the widened range give 3 x 64,512 / 60 = 3,226/s, which just fits.
(e) **Reuse connections** (keep-alive, pooling): the ceiling disappears and each request also saves the handshake RTTs and server accept cost. Next best: have the server close first, so the TIME_WAIT sockets sit on the many-address side;
`tcp_tw_reuse` is a mitigation, `tcp_tw_recycle` is removed and was unsafe behind NAT.
</details>

---

## Drill 6 (E): Little's law and pool sizing

An app instance sends 2,000 rps to a backend with mean service time 25 ms (p99 120 ms). (a) Average connections in use? (b) Connections occupied by the slowest 1% of requests at peak? (c) What pool size do you pick, and how do you handle waiting?
(d) The service runs 40 instances with that pool. What does the database see, and what if the database allows 200 connections?

<details><summary>Answer</summary>

(a) `N = lambda x W = 2,000 x 0.025 = 50` connections busy on average.
(b) If every request took the p99 time: `2,000 x 0.120 = 240`. Only 1% of requests are that slow, so their contribution is about `20 rps x 0.120 s = 2.4` extra connections: the tail adds a few connections on average, but during a latency incident, when many requests are slow, demand moves toward 240. Size the pool for the incident, not the average.
(c) Start with roughly 2x the average (**100**) for burst headroom (Erlang B: at pool = 50 an arrival finds the pool full about 10.5% of the time; at 60 about 2.2%; at 75 about 0.02%), set a **bounded wait for a slot** (for example 50-100 ms) so overload becomes fast errors, and alert on pool wait time.
(d) `40 x 100 = 4,000` connections, exceeding a 200-connection database limit by 20x. The correct number to size is the **sum** across instances: the database needs `2,000 rps x 25 ms = 50` busy connections in total, so pool maybe 3-5 per instance (40 x 5 = 200) or a connection pooler (pgbouncer) between. The per-instance pool and the server-side limit are two ends of one budget.
</details>

---

## Drill 7 (E): DNS cutover timeline

The record `api.example.com` has TTL 3600 s. You must move it to a new IP at 14:00 and want clients to be on the new IP, at worst, 60 s after the change. (a) When must you lower the TTL and to what? (b) If you lower it at 13:50 instead, what is the worst-case staleness? (c) What else can keep clients on the old IP beyond TTL? (d) What do you do after?

<details><summary>Answer</summary>

(a) A resolver can have cached the record at any moment up to the previous TTL's expiry; those caches hold the old answer for up to 3,600 s after your TTL change. So lower to 60 s at **13:00 or earlier** (at least one old TTL, 3,600 s, before the change), change at 14:00, and worst-case staleness is then 60 s.
(b) Lowered at 13:50: a resolver that cached at 13:49:59 still holds the 3,600 s entry until 14:49:59. Worst-case staleness at 14:00 is **49 minutes 59 s**, about 50 minutes.
(c) Resolvers enforcing a minimum TTL; JVM or application caches (JVM default 30 s without a security manager; forever with one); clients that resolve only at startup; **pooled keep-alive connections** which never re-resolve until they break (add a maximum connection age with jitter); negative caching if names were looked up before they existed.
(d) Keep the old target alive and serving until traffic drains (watch its request rate approach zero), then raise the TTL back (a short TTL costs authoritative load of roughly `1/TTL` per resolver and makes the authority a hotter dependency).
</details>

---

## Drill 8 (E): DNS failover time

Health-checked DNS failover: checks every 10 s, three consecutive failures mark an endpoint unhealthy, record TTL 60 s. Some clients also run an application cache of 30 s. (a) Best- and worst-case time from failure to all clients on the standby? (b) What changes with 30 s TTL? (c) What is the requirement that makes DNS failover the wrong tool?

<details><summary>Answer</summary>

Detection: the endpoint fails just after a passing check; failed checks occur at +10, +20, +30 s, so worst-case detection is **30 s** (best case, failing just before a check: 20 s).
Propagation: worst-case a resolver cached the old answer just before the update, so add the full **60 s** TTL; best-case the cache expires immediately (0 s).
Application cache: up to **30 s** more for those clients.

(a) Best case 20 s (plus 0 for cache). Worst case for plain resolver clients 30 + 60 = **90 s**; for clients with the 30 s application cache 30 + 60 + 30 = **120 s**. And clients with pooled
connections to a dead host only notice when the connection breaks or a read times out, so add your application timeouts.
(b) TTL 30 s: worst case 60 s (resolver-only), 90 s (with the app cache); the cost is about double the authoritative query load and a hotter dependency on the DNS provider.
(c) Any requirement of recovery in under about 10 s (or a few tens of seconds with 99% of clients): use a stable VIP with a load balancer doing the health checking, or anycast, with DNS only for coarse regional steering.
</details>

---

## Drill 9 (E): hit ratio, origin load and the shield

(a) 100,000 requests/s reach the edge. What origin rps results at 95%, 98%, 99.5% hit ratio? (b) 20 PoPs, 5,000 hot objects, TTL 300 s: how many origin fetches per second for those objects with no shield, and with a shield
(assume each PoP misses each object once per TTL)? (c) Why is request hit ratio not the same as byte hit ratio?

<details><summary>Answer</summary>

(a) Origin rps = `(1 - h) x 100,000`: 95% gives **5,000**, 98% gives **2,000**, 99.5% gives **500**. Going 95% to 99.5% divides origin load by 10; every missing percentage point is 1,000 rps here.
(b) No shield: each of 20 PoPs fetches each object once per 300 s: `20 x 5,000 / 300 = 333.3` fetches/s. With a shield, the shield fetches each object once per TTL: `5,000 / 300 = 16.7` fetches/s, a **20x reduction** (the number of PoPs). The price is an extra hop on a miss and a concentration point; PoP misses become shield hits.
(c) A few large objects (video, images) dominate bytes while thousands of small objects dominate requests: a cache can have 99% request hit ratio and 70% byte hit ratio. Origin **egress** follows the byte ratio; origin **CPU** and connection rate follow the request ratio. Report both.
</details>

---

## Drill 10 (E): size the news site

Use: 20 M DAU, 8 page views per user per day, peak = 5x average, 31 requests per page view (1 HTML + 30 sub-resources), cold-cache page view 1.5 MB on the wire, warm 0.3 MB, 40% cold, HTML request hit ratio 98%,
origin render cost 15 ms CPU, 60% target CPU utilization. Compute: page views/s average and peak; edge requests/s at peak; peak edge egress in Gbps; origin HTML rps at peak; origin cores at 95%, 98%, 99.5% hit ratio.

<details><summary>Answer</summary>

* Page views/day = 20e6 x 8 = 160e6. Average = 160e6 / 86,400 = **1,852 views/s**. Peak (5x) = **9,259 views/s**.
* Edge requests/s at peak = 9,259 x 31 = **287,037/s** (about 290k; browser-cache hits would reduce it).
* Average bytes per view = 0.4 x 1.5 + 0.6 x 0.3 = 0.78 MB. Peak egress = 9,259 x 0.78 MB = 7,222 MB/s = 57.8 Gbps (**about 58 Gbps**), spread over many PoPs.
* Origin HTML at 98% hit: 9,259 x 0.02 = **185 rps**.
* Per-core capacity: 1 / 0.015 s = 66.7 rps. At 60% utilization: 40 rps per core.
  * 95% hit: 463 rps, 463 / 40 = 11.6, so **12 cores**.
  * 98% hit: 185 rps, 4.6, so **5 cores**.
  * 99.5% hit: 46 rps, 1.2, so **2 cores** (plus N+1 for failure: 3).
* Sensitivity: the egress number is dominated by the cold fraction (each point of cold share is 0.012 MB per view, so 10 points is about 8.9 Gbps); the origin core count is dominated by the hit ratio, so a drop from 98% to 90% (for example, after a key-fragmentation bug) multiplies origin load by 5.
</details>

---

## Drill 11 (E): TLS handshake CPU

A TLS terminator sees 5,000 new connections/s, all full handshakes. (a) With RSA-2048 signing at about 1.0 ms of CPU per handshake, how many cores at 60% target utilization? (b) With ECDSA P-256, about 10x cheaper? (c) What does session resumption change? (d) The terminator restarts: 600,000 clients reconnect over 30 s. Does the previous sizing cover it?

<details><summary>Answer</summary>

(a) 5,000 x 1.0 ms = 5.0 core-seconds per second, so 5 cores fully busy; at 60% target: `5 / 0.6 = 8.3`, so **9 cores**.
(b) 5,000 x 0.1 ms = 0.5 cores; at 60%: 0.83, so **1 core** (plus bulk encryption and the rest of the work).
(c) Resumed handshakes skip the certificate signature (PSK/ticket), cutting CPU by a large factor and removing one round trip in TLS 1.2; tickets require all terminators to share ticket keys, and 0-RTT data must be restricted to idempotent requests.
(d) 600,000 / 30 s = 20,000 handshakes/s, **4x the steady rate**: with RSA that is 20 core-seconds per second (33 cores at 60%), with ECDSA about 2 cores (3.3 at 60%). Capacity for the steady state does not cover a restart herd; either spread reconnects (jitter, draining),
keep terminators stateful-warm via session tickets, or size for the herd. These figures assume the stated per-handshake costs; measure yours with `openssl speed`.
</details>

---

## Drill 12 (E): Nagle plus delayed ACK

A client writes a request in two small writes (head, then final CRLF) on one connection with Nagle enabled, and the server's delayed ACK adds 40 ms. Round trip on the network is 0.5 ms and the server needs 0 ms. (a) What is the per-request latency and the maximum request rate of one connection? (b) With one write or TCP_NODELAY? (c) How many connections does the client need to reach 2,000 rps in the bad case?

<details><summary>Answer</summary>

(a) Latency = 40 ms (delay) + 0.5 ms = **40.5 ms**; a connection serving requests serially does `1 / 0.0405` = **24.7 requests/s**.
(b) Without the stall: 0.5 ms, so `1 / 0.0005` = **2,000 requests/s** per connection: an 81x difference.
(c) `2,000 x 0.0405 = 81` connections (Little's law) in the bad case, versus 1 in the good case. The symptom is a flat +40 ms at both p50 and p99 (a timer, not load), and a backend with idle CPU. The fix is one `write` per message (or `writev`) and `TCP_NODELAY` on latency-sensitive sockets.
</details>

---

## Drill 13 (E): reconnect storm

2,000,000 WebSocket clients are connected to a gateway tier that can complete 25,000 handshakes/s in total. A deploy drops every connection at once. (a) If all clients reconnect immediately, how long is the tier saturated, ignoring retries? (b) Clients use full-jitter backoff with base 1 s, cap 60 s. Is a window of 60 s enough? (c) What window gives 67% utilization? (d) What if a new TLS configuration triples handshake cost?

<details><summary>Answer</summary>

(a) `2,000,000 / 25,000 = 80 s` of continuous saturation, and during it clients time out and retry, adding load (the real duration is longer).
(b) Spread uniformly over 60 s the arrival rate is `2,000,000 / 60 = 33,333/s`, which is **1.33x** capacity: still overloaded (the queue grows and retries resume). Full jitter helps only if the spread window is wide enough.
(c) Utilization `U = 2,000,000 / (W x 25,000) = 0.67` gives `W = 2,000,000 / (0.67 x 25,000) =` about **120 s** (at W = 120 s the rate is 16,667/s, 66.7%).
(d) Capacity falls to 8,333/s: the saturation time becomes 240 s and a 67% target needs a window of 360 s. Therefore: cap the window by also adding capacity (autoscaling headroom), drain connections gradually on deploy (close 1% per few seconds), serve resume tokens that make the reconnect cheaper, and use `GOAWAY`-style signals with randomized delays. Real clients also need exponential growth of the window with repeated failure, which a flat jitter does not provide.
</details>

---

## Drill 14 (F): the intermittent 502

Symptom: a load balancer (idle timeout 60 s) in front of an application server (keep-alive timeout 5 s) returns 502 on about 0.3% of requests, always on reused connections, with the backend CPU idle and no errors in its logs. A client sends one request per
connection every 20 s on average. (a) Explain the mechanism. (b) At what request spacing does the failure rate approach 100% versus near 0, and why is there a residual rate even for fast spacing? (c) Fix it, and name the retry rule.

<details><summary>Answer</summary>

(a) The server closes an idle connection after 5 s; the LB does not know until it uses the connection (its own timeout is 60 s). The LB sends a request on a connection the server already closed; the server's kernel answers with RST (or the FIN had
already arrived and the write fails), and the LB returns 502. The server's application never saw the request, hence idle CPU and empty logs. Mechanism: `T_server (5 s) < T_lb (60 s)`.
(b) Any reuse after an idle gap longer than 5 s but within 60 s hits a closed connection: a connection reused every 20 s would fail on **every** reuse (100% of reuses), while gaps clearly under 5 s (for example, every 3 s) almost never fail. The residual rate for fast spacing is the
race when the gap is within a network RTT of 5 s: the server's FIN and the LB's request cross on the wire. Overall 0.3% reflects that most connections see short gaps with a few long-gap reuses (and the LB's retry or the pool's expiry hides most).
(c) Make the **server idle timeout greater than the LB's** (for example 75 s against 60 s) so that the side with the shortest timeout is always the one that closes first; also have the LB retry **idempotent** requests once on a fresh connection when a reused one fails before any response byte arrives. Non-idempotent requests need idempotency keys.
</details>

---

## Drill 15 (F): retries multiply load

A user request passes browser -> API gateway -> order service -> payment service -> database. The gateway, the order service and the payment service each retry a failed call up to 3 attempts total (so 2 retries). The database is failing every call for 10 s. (a) How many attempts reach the database per user request? (b) The system takes 1,000 user requests/s. What does the database see, and what
is the effect on recovery? (c) Which rules fix it?

<details><summary>Answer</summary>

(a) Attempts multiply at each layer that retries: the payment service makes 3 database attempts per call; the order service makes 3 calls to payment; the gateway makes 3 calls to the order service. Database attempts per user request = `3 x 3 x 3 =` **27** (and the browser's own retry would make it 54).
(b) 1,000 x 27 = **27,000 database attempts/s** against a database that was handling 1,000/s: a 27x overload that keeps the database down after the original fault clears (the metastable failure pattern). With only the two innermost layers retrying it would be 9x.
(c) Retry at **one** layer (usually the one closest to the failing call); use **retry budgets** (retries limited to about 10% of requests); exponential backoff with full jitter; deadlines propagated so inner timeouts are shorter than outer; circuit breakers to stop calling a failing dependency; load shedding at the database or its proxy; idempotency keys so retries are safe.
</details>

---

## Drill 16 (F): purge everything

Edge traffic is 100,000 rps at a 98% hit ratio; origin capacity is 3,000 rps. A deploy script purges the entire cache. 20 PoPs; 20,000 distinct URLs account for nearly all traffic in the next minute. (a) What origin load appears immediately? (b) With per-PoP request coalescing, how many origin fetches are needed and how long does the origin take to serve them? (c) With a shield plus coalescing? (d) What would have avoided user impact?

<details><summary>Answer</summary>

(a) Normal origin load is 2% x 100,000 = 2,000 rps (67% of capacity). After a purge, nearly all hot-URL requests miss at the start: up to **100,000 rps** offered, **33x** the origin's capacity; the origin queues, times out, errors, and (without negative caching or stale serving) those errors may themselves be cached or retried.
(b) Per-PoP coalescing: one fetch per URL per PoP = `20 x 20,000 = 400,000` fetches. At 3,000 rps that is `400,000 / 3,000 =` **133 s** of origin saturation.
(c) Shield + coalescing: one fetch per URL = **20,000** fetches, `20,000 / 3,000 =` **6.7 s**. Much better, still a visible stall for cold keys.
(d) Never purge-all as a deploy step. Use versioned asset URLs; **soft purge** (mark stale) so `stale-while-revalidate` serves old content while the refetch happens in the background; purge by surrogate key (only the articles that changed); jittered TTLs; origin load shedding and negative caching of 5xx for a few seconds; and a purge rate limit.
</details>

---

## Drill 17 (R): MTU, tunnels and the black hole

A service runs on an overlay network with VXLAN (50 bytes of overhead) on top of Ethernet with a 1,500-byte physical MTU. (a) What is the MTU inside the overlay and the TCP MSS (IPv4, no options)? (b) Which `ping` command probes it? (c) Users report that small requests work, but responses over about 1,400 bytes hang. Explain, and give three fixes.

<details><summary>Answer</summary>

(a) Overlay MTU = 1,500 - 50 = **1,450**; MSS = 1,450 - 40 (IPv4 + TCP headers) = **1,410** (1,398 with TCP timestamps).
(b) `ping -M do -s 1422 HOST` (payload = MTU - 28 for IP + ICMP headers; 1,450 - 28 = 1,422). Payload 1,423 should fail with "message too long" or "frag needed"; on a correct path 1,422 succeeds.
(c) If a sender uses an MSS of 1,460 (because it assumed a 1,500 MTU) and a hop in the path has MTU 1,450, packets with DF set larger than 1,450 are dropped there; the router should send ICMP "fragmentation needed", but a firewall dropping ICMP creates a **PMTU black hole**: the handshake (small packets) and short responses work; anything above the MTU (a TLS certificate flight, a large response) hangs. Fixes: allow ICMP type 3 code 4 (and "Packet Too Big" in IPv6); **MSS clamping** at the gateway (rewrite the SYN's MSS to 1,410); set the interface MTU consistently on all hosts (1,450 inside the overlay); `tcp_mtu_probing=1`.
</details>

---

## Drill 18 (D): redraw from memory

Close the README and draw these three diagrams on paper or in Mermaid; then compare with the README and score yourself against the checklists.

1. The TCP state machine for both the active opener and the active closer, including where TIME_WAIT is and its duration.
2. DNS resolution of `news.example.com` through a recursive resolver with a cold cache: stub, recursive, root, TLD, authoritative; labels for TTL and caching at each step.
3. The request path of a global news site: reader, DNS, edge PoP, shield, origin, with the connection reuse points and the three timeouts that must be ordered.

<details><summary>Answer</summary>

Checklists (one point each; 6+ of 8 per diagram is a pass):

**TCP state machine.** (1) CLOSED, LISTEN, SYN_SENT, SYN_RCVD, ESTABLISHED present; (2) client connect: SYN_SENT after sending SYN; (3) server: LISTEN to SYN_RCVD on SYN, to ESTABLISHED on ACK; (4) active close: FIN_WAIT_1 then FIN_WAIT_2 then TIME_WAIT; (5) passive close: CLOSE_WAIT then LAST_ACK then CLOSED; (6) TIME_WAIT lasts 2 x MSL, 60 s on Linux, and sits on the side that closed first; (7) the handshake is three packets and the client can send data with the third; (8) you marked the states where a pooled-connection bug leaks (CLOSE_WAIT piling up means the application is not closing).

**DNS.** (1) stub sends one recursive query to the resolver; (2) resolver checks cache first; (3) on a miss: root gives a referral to `.com`; (4) TLD gives a referral to `example.com` NS; (5) authoritative returns the A record with TTL; (6) resolver caches the answer and the NS referrals for their own TTLs; (7) the stub receives the remaining TTL; (8) negative answers cached for the SOA minimum; cold path is 3-4 sequential RTTs from the resolver.

**Global delivery path.** (1) DNS or anycast steering to the nearest PoP; (2) TLS terminated at the edge; (3) edge cache with a normalized key; (4) miss to a shield/tier-2 cache; (5) shield miss to origin over pooled, warm connections; (6) request coalescing at edge and shield; (7) idle timeouts ordered with the outermost smallest (client < CDN < LB < app) and request deadlines ordered so inner layers fail first; (8) stale-while-revalidate/stale-if-error behaviours and the purge path drawn as a separate arrow.
</details>
