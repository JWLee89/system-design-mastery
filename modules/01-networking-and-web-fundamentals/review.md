# Module 01 review: networking and web fundamentals

Part A has 20 self-check questions: answer aloud or in writing before opening the answer. Part B has four interview-style prompts, scored against a rubric.
Target: at least 16 of 20 in Part A without hints, and an average of 3 (out of 4) on the Part B rubric. Record what you missed and revisit that README section.

---

## Part A: self-check questions

**Q1.** Why does a TCP connect succeed against a server process that is hung (frozen, not crashed)? What does that imply for health checks?

<details><summary>Answer</summary>

The three-way handshake is completed by the **kernel**, which places the established connection in the listening socket's accept queue; the application only needs to call `accept()` later. A hung process therefore still "accepts" connections until the accept queue is full
(then SYNs or final ACKs are dropped and clients see 1 s, 3 s, 7 s... connect stalls). A health check that merely opens a port is not testing the application; it must send a request and require a correct response within a deadline.
</details>

**Q2.** How many round trips to the first response byte for HTTPS with TLS 1.3 on a fresh connection, a reused connection, and HTTP/3 fresh? What dominates for a user 200 ms from the server?

<details><summary>Answer</summary>

Fresh TLS 1.3 over TCP: 1 (TCP) + 1 (TLS) + 1 (request) = **3 RTT** (600 ms at 200 ms). Reused: **1 RTT** (200 ms). HTTP/3 fresh: **2 RTT** (400 ms); 0-RTT resumption: 1. At 200 ms the round trips dominate everything on the server side, so the highest-value changes are reusing connections, terminating TLS at a nearby edge, and serving from a cache near the user.
</details>

**Q3.** State the ephemeral-port ceiling on new connections to one destination and say how to see it coming.

<details><summary>Answer</summary>

`ports / TIME_WAIT` = 28,232 / 60 s about **470 new connections/s** with the default Linux range and the client closing first (about 1,075/s with 1024-65535). It is per `(destination ip, port)`. Early signals: `ss -s` showing large `timewait` counts, `connect()` failing with `EADDRNOTAVAIL`, throughput plateaued at a constant rate with the server idle. Fix by reusing connections.
</details>

**Q4.** Who holds TIME_WAIT, why does it exist, and which popular "fix" should you never use?

<details><summary>Answer</summary>

The side that sends the first FIN (active closer). It exists to retransmit the final ACK if lost and to keep old segments of the previous incarnation of the 4-tuple from corrupting a new connection. It is 60 s on Linux (compile-time constant). Never use `tcp_tw_recycle` (removed in Linux 4.12; it broke clients behind NAT). `tcp_tw_reuse` (outgoing, needs timestamps) is acceptable; `SO_LINGER` with timeout 0 turns closes into RSTs and can discard data.
</details>

**Q5.** What is the slow-start round-trip count for 100 KB and 1 MB (IW10, MSS 1,460), and what does it say about "bandwidth"?

<details><summary>Answer</summary>

100 KB = 69 segments: after 3 RTTs 10 x (2^3 - 1) = 70 are sent, so **3 RTTs**. 1 MB = 685 segments (1,000,000 / 1,460 = 684.9): after 7 RTTs 1,270 >= 685, after 6 RTTs 630 < 685, so **7 RTTs**. At 100 ms that is 300 ms and 700 ms regardless of link speed: short transfers are latency-bound, not bandwidth-bound.
</details>

**Q6.** A single TCP connection has a 64 KiB window on a 100 ms path. What is its throughput ceiling, and what two things raise it?

<details><summary>Answer</summary>

`window / RTT = 65,535 x 8 / 0.1 = 5.2 Mbps`, independent of link capacity. Raise it with **window scaling** plus larger socket buffers (autotuning, unless the application pins `SO_RCVBUF`), and use multiple parallel connections/ranges or move the data closer. The ideal window is the BDP: `B x RTT / 8`.
</details>

**Q7.** Explain the Nagle plus delayed ACK interaction and give two fixes.

<details><summary>Answer</summary>

Nagle holds a small write while earlier data is unacknowledged; a receiver with delayed ACK waits (about 40 ms on Linux) hoping to piggyback the ACK. A write-write-read pattern (head then body as two small writes) blocks the second write until the ACK, so each request costs about +40 ms at every percentile. Fixes: send each message in **one write** (or `writev`), and set `TCP_NODELAY` on latency-sensitive sockets.
</details>

**Q8.** What is head-of-line blocking at the TCP layer, and how does it make HTTP/2 worse than HTTP/1.1 on a lossy link?

<details><summary>Answer</summary>

TCP delivers bytes in order, so a lost segment holds back all later bytes until it is retransmitted (at least an RTT, often an RTO of 200 ms+). HTTP/2 multiplexes many streams on **one** TCP connection, so one lost packet stalls all streams; HTTP/1.1 spreads requests over about 6 connections so a loss stalls one. At around 1-2% loss HTTP/2 over TCP can lose to several HTTP/1.1 connections. QUIC removes the cross-stream blocking by delivering streams independently.
</details>

**Q9.** Server idle timeout 5 s, load balancer idle timeout 60 s. What fails, how does it present, and what is the rule?

<details><summary>Answer</summary>

The server closes idle connections before the LB does; the LB reuses a dead connection, gets a RST (or EOF) and returns an intermittent 502 while the backend shows idle CPU and clean logs. Rule: **the server-side idle timeout must be greater than the client/LB idle timeout** (so the party that wants to reuse is always the one to expire the connection first), plus the client retries idempotent requests once on a fresh connection when a reused one fails before any response byte. Expire pooled idle connections before the server's timeout.
</details>

**Q10.** Why is retrying a POST after a reset on a reused connection dangerous, and what makes it safe?

<details><summary>Answer</summary>

If the request bytes were written, you cannot know whether the server processed it before the connection died; a blind retry can double-charge or double-create. It becomes safe when the operation is idempotent by design or carries an **idempotency key** that the server deduplicates (module 05/10 topics). GET, HEAD, PUT and DELETE are idempotent by HTTP semantics; POST is not.
</details>

**Q11.** Size a connection pool: 2,000 rps, mean service time 25 ms. What is the average number of busy connections, and what happens if the pool equals exactly that number?

<details><summary>Answer</summary>

`N = lambda x W = 2,000 x 0.025 = 50`. A pool of exactly 50 is saturated whenever the instantaneous demand exceeds the average, which is about **10% of the time** for Poisson arrivals (Erlang B at 50 servers, offered load 50 = 10.5%). Provision about 1.5-2x (75-100) plus a bounded wait for a slot, and remember that servers see `pool x instances`.
</details>

**Q12.** What is the maximum staleness after a DNS record change, and what must you do before a planned change to bound it?

<details><summary>Answer</summary>

Worst case equals the **old** TTL (a resolver may have cached the old record an instant before the change), plus extra caching by applications and enforced minimum TTLs. Lower the TTL at least one old TTL before the change, change the record, keep the old target serving until traffic drains, then raise the TTL again. Pooled connections never re-resolve, so add a max connection age with jitter.
</details>

**Q13.** What is negative caching and how can it bite a rollout?

<details><summary>Answer</summary>

Resolvers cache NXDOMAIN/NODATA answers for the SOA minimum (negative) TTL (RFC 2308). If a client queries a name before the record exists, the answer "does not exist" can persist for that TTL after you create the record. Create the record before anything looks it up, or keep the SOA minimum small.
</details>

**Q14.** GeoDNS versus anycast: what does each steer by, and what is each one's main weakness?

<details><summary>Answer</summary>

GeoDNS answers by the **resolver's** address (or EDNS client subnet): wrong when users use a distant public resolver, and bounded by TTL and client caching for failover. Anycast announces one prefix from many sites via BGP and sends packets to the topologically nearest: it fails over in seconds-minutes, but BGP picks by AS path rather than latency, a route change mid-connection can reset long TCP connections, and you need your own prefix/ASN or a provider's network. Many CDNs use anycast for the edge and DNS for coarse steering.
</details>

**Q15.** What is the difference between `no-cache`, `no-store`, `private`, and `s-maxage`?

<details><summary>Answer</summary>

`no-store`: do not store at all. `no-cache`: store, but revalidate with the origin before every reuse (a conditional request, possibly a 304). `private`: only the end user's browser may store it, never a shared cache. `s-maxage=N`: freshness lifetime for **shared** caches (CDNs) only, overriding `max-age` there. Mixing up `no-cache` and `no-store` is the classic mistake.
</details>

**Q16.** Name four ways to get a low CDN hit ratio and the fix for each.

<details><summary>Answer</summary>

(1) **Key fragmentation** (tracking parameters, parameter order, case, trailing slash): normalize the key and prefer an allowlist of parameters. (2) **`Vary: Cookie` or `Vary: User-Agent`**: remove, or collapse to a few variants (`Accept-Encoding` to 2-3 values). (3) **Short or missing TTLs on cacheable content**: raise TTL, use versioned URLs with `immutable`, purge by surrogate key. (4) **Cold or many separate PoPs**: add an origin shield. Also: cookies set on every response, caching disabled by `Set-Cookie`, small caches evicting the long tail (check with a cache-size sweep).
</details>

**Q17.** Going from 95% to 99% hit ratio at 50,000 rps: origin load before and after, and why shield and coalescing matter on top.

<details><summary>Answer</summary>

Origin = `(1 - h) x 50,000`: 2,500 rps at 95% and 500 rps at 99%, a **5x** reduction. A shield cuts origin fetches per object per TTL from `P` (number of PoPs) to about 1; request coalescing collapses concurrent misses for the same key into one origin fetch (preventing the stampede at expiry and after a purge).
</details>

**Q18.** SSE versus WebSocket versus long polling: choose for (a) a live blog, (b) a chat, (c) an environment where proxies are hostile.

<details><summary>Answer</summary>

(a) Live blog: one-way, server to client, modest rate: **SSE** (HTTP, automatic reconnect with `Last-Event-ID`, proxy friendly if buffering is disabled). (b) Chat: bidirectional low-latency messages: **WebSocket**, with application heartbeats, resume logic and backoff. (c) Hostile proxies/firewalls: **long polling** is the most compatible, at the cost of header overhead per message. For each: send heartbeats more often than the shortest idle timeout on the path (20-30 s typical), and jitter reconnects.
</details>

**Q19.** What does a reconnect storm look like, and what are three mitigations?

<details><summary>Answer</summary>

After a server, LB or region restart, N clients reconnect at the same instant: the tier saturates on handshakes (1M clients at 20,000 handshakes/s = 50 s of saturation), clients time out and retry, load grows (metastable). Mitigations: exponential backoff with **full jitter** and a wide enough window; connection-draining deploys (close gradually); cap connection age with jitter; autoscale headroom for handshake capacity; cheap resume (tickets/tokens); server-side admission control returning `Retry-After`.
</details>

**Q20.** An engineer proposes `proxy_cache_lock` or "coalescing" for the news site. What problem does it solve, and what must be configured so it does not itself become an outage?

<details><summary>Answer</summary>

It collapses concurrent misses for the same key into one origin fetch, protecting the origin from stampedes at expiry, after a purge, and for a viral article. Followers wait for the leader, so you must set a **lock timeout** and a stale policy (`stale-while-revalidate`, `proxy_cache_use_stale updating`) so a hung origin fetch does not block every follower; and bound the waiting so overload turns into fast errors or stale content, not an unbounded queue.
</details>

---

## Part B: interview-style prompts

Time each at 35-45 minutes, speaking or writing as if to a senior interviewer. State assumptions with numbers. Record your answer, then score it against the rubric below (ideally with a peer).

**Prompt 1: "The site is fast in the US and slow in Asia."** A news site serves from one US region. Readers in Asia report page loads of 3-4 seconds; US readers see 600 ms. Diagnose and propose a fix, in order of effort and payoff.
Expected content: decompose a page load into DNS, TCP, TLS, TTFB, transfer; the RTT difference (about 60 ms vs 200 ms) multiplied by sequential round trips (TLS 1.2: 4 RTT = 800 ms before the first byte); request count and critical-path depth;
slow start for the HTML; then CDN with edge TLS termination and caching, connection reuse to origin, HTTP/2 or HTTP/3, cache key hygiene, only afterwards regional origins and their consistency costs. Measure first (`curl -w` timing breakdown, RUM by region).

**Prompt 2: "Design the delivery path for a breaking-news spike."** Traffic jumps 10x in two minutes on 20 URLs; the origin handles 3,000 rps. Design what happens at DNS, the edge, the shield and the origin, and what breaks first.
Expected content: edge hit ratio arithmetic; request coalescing, shield, `stale-while-revalidate`, TTL and purge design for the front page, jittered TTLs, negative caching, origin load shedding, how the system behaves when the origin is down (stale-if-error), pre-warming, and the purge-all
anti-pattern with numbers.

**Prompt 3: "We get random 502s after we moved behind a new load balancer."** Walk through your investigation and prevention.
Expected content: connection reuse and idle-timeout mismatch; reading `ss`, `tcpdump` (FIN then request then RST), LB logs for upstream reset; the timeout ordering rule; retry rules for idempotent vs non-idempotent requests; max connection age; health checks versus real traffic;
header-size and `Connection` header handling; also the observation that backends show nothing wrong.

**Prompt 4: "Support 500,000 concurrent live-blog readers and survive a deploy."** Choose the protocol and design the connection tier.
Expected content: SSE vs WebSocket decision; per-connection memory and file-descriptor limits (C10K/C1M, epoll), kernel tuning that actually matters; heartbeats against idle timeouts of the CDN/LB/NAT (shortest first);
fan-out via a broker rather than per-socket logic; reconnect storm math (for example, 500,000 clients at 25,000 handshakes/s = 20 s minimum, so window >= 40 s for 50% utilization), jittered backoff, draining deploys; what the CDN can and cannot do for long-lived connections; a fallback to polling with cacheable responses.

### Scoring rubric (score each row 0-4; total out of 32 per prompt, then divide by 8 for the average)

| Dimension | 0 | 1 | 2 | 3 | 4 |
|---|---|---|---|---|---|
| Problem framing and clarifying questions | none | one generic question | asks for scale and latency but not for the user mix | clarifies scale, geography, read/write mix, SLOs | also states assumptions numerically and what would change the design |
| Quantification | none | adjectives | some numbers, units missing | numbers with units and correct arithmetic | numbers derived from stated assumptions, with a sensitivity note |
| Mechanism accuracy | wrong mechanism | partly right | mostly right with one error | correct (RTT counts, keep-alive, TTLs, cache semantics) | correct and precise: cites the specific counter, header or timeout that shows it |
| Trade-offs | one option only | options listed, no comparison | comparison without criteria | criteria tied to requirements, a decision | decision plus the conditions under which you would reverse it |
| Failure reasoning | none | happy path only | names one failure | several failures with detection and mitigation | covers overload, partial failure, recovery herd, and what you would test |
| Layering and ordering | confused | mentions layers | correct layers | correct layers and timeouts ordering | also covers retries, idempotency and budgets across layers |
| Diagnosis method (prompts 1, 3) / scaling method (2, 4) | guesswork | tools named | tools plus a hypothesis | hypothesis-driven, ordered by cost | measured evidence for each step and a rollback |
| Communication | rambling | disorganized | clear but long | structured, diagrams or numbered steps | concise, structured, checks understanding with the interviewer |

Interpretation of the average: **below 2.0**: re-read README sections 3, 6, 9 and redo labs 2 and 7; **2.0-2.9**: solid on facts, practice quantifying and trade-off articulation; **3.0-3.5**: ready for the module's capstone work; **above 3.5**: strong.
Common point-losing traps (README 15): answering "the database" before decomposing the latency, giving numbers without assumptions, claiming a CDN solves personalized traffic, and recommending DNS failover without computing worst-case failover time.
