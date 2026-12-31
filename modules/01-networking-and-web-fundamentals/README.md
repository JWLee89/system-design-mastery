# Module 01: Networking and web fundamentals for system design

Every distributed system is a set of programs that talk over a network, and almost every production incident
that is not a pure logic bug is a network behaving in a way the author did not model. This module gives you
the working model of the network that a staff-level engineer carries around: what a connection costs, why
distance matters, where time goes in a request, what runs out first under load, and how it fails.

You will not memorize RFCs. You will be able to look at "p99 latency tripled after we added a load balancer"
or "the batch job fails after 28,000 requests" and know which three counters to read.

Files in this module: `README.md` (this lesson), `labs.md`, `project.md`, `drills.md`, `review.md`.
Prerequisite: none beyond being able to use a shell. Tools: `sdm` (see `tools/CONTRACT.md`), Docker, and
`dig`, `curl`, `ss`, `tcpdump` (on macOS, run the Linux tools inside a container; the labs say how).

---

## 1. Why this matters: what goes wrong without it

| Symptom in production | Typical network-level root cause |
|---|---|
| Latency is fine in the same region, terrible for users in Asia | Round trips times distance. A page needing 6 sequential round trips at 180 ms RTT is >1 s before any server work. |
| "Cannot assign requested address" or `connect()` timeouts at a few hundred new connections per second | Ephemeral port exhaustion; sockets stuck in TIME_WAIT; no connection reuse. |
| Random 502s from the load balancer, only on idle-ish traffic | Backend closes keep-alive connections before the LB does; the LB reuses a connection that is already dead. |
| Large downloads from a far region run at 5 Mbps on a 1 Gbps link | Window-limited throughput: bandwidth-delay product exceeds the window. |
| 40 ms added to small request/response exchanges | Nagle's algorithm interacting with delayed ACK. |
| A new deployment cut over, but 5% of clients still hit the old IP for an hour | DNS TTL ignored or extended by resolvers, JVM and client-side caches. |
| Chat or live-dashboard fleet gets "thundering herd" after a deploy | Millions of WebSocket clients reconnect simultaneously with no jitter. |
| One lossy mobile user stalls every image on the page | TCP head-of-line blocking beneath multiplexed HTTP/2 streams. |
| Origin melts when a viral article is published | Cache key fragmentation, cold CDN, no request coalescing, no origin shield. |

The common thread: **the network has costs (round trips, handshakes, state in the kernel and in middleboxes)
and limits (ports, windows, queues, file descriptors, MTU) that are invisible in a function call and
dominant in a distributed system.** A design that ignores them works on a laptop and fails at scale.

---

## 2. Mental model first

### 2.1 Latency is a sum of round trips, bounded by physics

Stop thinking in "requests". Think in **round trips (RTTs)** and **bytes in flight**. A single HTTPS request
to a cold server on a fresh connection looks like this:

```mermaid
sequenceDiagram
    participant C as Client
    participant D as DNS resolver
    participant S as Server
    C->>D: A? news.example.com
    D-->>C: 203.0.113.10 (TTL 60)
    Note over C,S: TCP handshake: 1 RTT
    C->>S: SYN
    S-->>C: SYN-ACK
    C->>S: ACK
    Note over C,S: TLS 1.3 handshake: 1 RTT
    C->>S: ClientHello (key share)
    S-->>C: ServerHello, Certificate, Finished
    C->>S: Finished + HTTP GET (first app data)
    S-->>C: HTTP 200 (first bytes)
```

Counting RTTs to **first response byte** (excluding DNS and server think time):

| Protocol stack | Fresh connection | Resumed / reused connection |
|---|---|---|
| HTTP/1.1 over TCP, no TLS | 1 (TCP) + 1 (request) = 2 RTT | 1 RTT (keep-alive) |
| HTTPS, TLS 1.2 over TCP | 1 + 2 + 1 = 4 RTT | 1 + 1 + 1 = 3 RTT (session resumption, 1-RTT abbreviated handshake); 1 RTT if connection reused |
| HTTPS, TLS 1.3 over TCP | 1 + 1 + 1 = 3 RTT | 1 + 0 + 1 = 2 RTT with 0-RTT early data; 1 RTT if connection reused |
| HTTP/3 over QUIC | 1 (combined transport+crypto) + 1 = 2 RTT | 0-RTT resumed: 1 RTT; connection reused: 1 RTT |

At 100 ms RTT, a fresh TLS 1.2 connection costs 400 ms before the first byte of the response; a reused
connection costs 100 ms. **Connection reuse is the single largest network optimization available to most
systems**, which is why Section 6 is long.

### 2.2 The speed of light is not negotiable

Light in optical fiber travels at roughly 2/3 c, about 200,000 km/s, i.e. about **5 microseconds per km one
way**, 10 microseconds per km round trip. Real routes are 1.2x to 2x longer than great-circle distance and add
queueing and equipment delay. Approximate minimum RTTs:

| Path | Great-circle km (approx.) | Theoretical min RTT (fiber) | Typical measured RTT (approx.) |
|---|---|---|---|
| Same availability zone | <1 | ~0.05 ms | 0.1-0.5 ms |
| Cross-AZ, same region | 10-100 | 0.1-1 ms | 0.5-2 ms |
| US East to US West | ~4,000 | ~40 ms | 60-80 ms |
| New York to London | ~5,600 | ~56 ms | 65-80 ms |
| US West to Tokyo | ~8,300 | ~83 ms | 100-130 ms |
| Sydney to London | ~17,000 | ~170 ms | 250-300 ms |

Rules of thumb: **no software optimization beats moving the data closer** (CDN, regional deployment, edge
termination). Anything you do sequentially across a long path costs N x RTT. Measure your own paths; these
numbers are order-of-magnitude.

### 2.3 Layers, as an engineer uses them

```mermaid
flowchart TB
    A["Application: HTTP, gRPC, DNS, your protocol"] --> B["Security: TLS (or QUIC crypto)"]
    B --> C["Transport: TCP (reliable byte stream) or UDP (datagrams) or QUIC (streams over UDP)"]
    C --> D["Network: IP (best-effort packets, routing, NAT, MTU)"]
    D --> E["Link: Ethernet, Wi-Fi, fiber"]
```

What each layer promises, and what it does **not**:

* IP: best-effort. Packets may be dropped, duplicated, reordered, fragmented. No delivery guarantee.
* UDP: IP plus ports and a checksum. 8-byte header. No connection, ordering, retransmission or congestion control.
* TCP: an ordered, reliable, congestion-controlled **byte stream**. It does not preserve message boundaries,
  it does not tell you when the peer has *processed* your data (only that the peer's kernel ACKed it), and it
  cannot tell you whether the peer is alive without sending traffic.
* TLS: confidentiality, integrity, server authentication on top of a byte stream.
* HTTP: request/response semantics, caching, content negotiation.

---

## 3. TCP, precisely

### 3.1 Handshake and state machine

```mermaid
stateDiagram-v2
    [*] --> CLOSED
    CLOSED --> SYN_SENT: client connect()
    CLOSED --> LISTEN: server listen()
    LISTEN --> SYN_RCVD: recv SYN, send SYN-ACK
    SYN_SENT --> ESTABLISHED: recv SYN-ACK, send ACK
    SYN_RCVD --> ESTABLISHED: recv ACK
    ESTABLISHED --> FIN_WAIT_1: close() send FIN
    FIN_WAIT_1 --> FIN_WAIT_2: recv ACK
    FIN_WAIT_2 --> TIME_WAIT: recv FIN, send ACK
    ESTABLISHED --> CLOSE_WAIT: recv FIN
    CLOSE_WAIT --> LAST_ACK: close() send FIN
    LAST_ACK --> CLOSED: recv ACK
    TIME_WAIT --> CLOSED: 2*MSL (60 s on Linux)
```

Key facts:

* The client can send data in the third packet (the ACK), so connection setup costs **1 RTT** before the first
  request byte arrives, not 1.5.
* A connection is identified by the **4-tuple** (src IP, src port, dst IP, dst port). Uniqueness of the
  4-tuple, not of the port, is the real constraint (Section 3.5).
* **TCP Fast Open** (RFC 7413) allows data in the SYN on repeat connections; deployment has been limited by
  middleboxes and security concerns. Do not design around it.
* The sockets API hides all of this: `connect()` returns after the SYN-ACK; `accept()` returns an already
  established connection from the **accept queue**.

### 3.2 Listen backlog and SYN queue (Linux)

Two queues exist per listening socket:

1. **SYN queue** (half-open, SYN_RCVD). Bounded by `net.ipv4.tcp_max_syn_backlog` and the listen backlog.
   When full, new SYNs are dropped, or **SYN cookies** (`net.ipv4.tcp_syncookies`) encode state in the
   sequence number so no queue entry is needed. SYN cookies defend against SYN floods at the cost of losing some
   TCP options.
2. **Accept queue** (established, not yet `accept()`ed). Size is `min(backlog argument to listen(), net.core.somaxconn)`.
   `somaxconn` defaulted to 128 until Linux 5.4 and 4096 since then (kernel and distro dependent: check
   `sysctl net.core.somaxconn`). If the application is slow to call `accept()`, this queue fills, and the
   kernel drops the final ACK (or the SYN); the client believes it is connected while the server has not
   accepted, and eventually retransmits.

How you see it:

```
$ ss -ltn          # for LISTEN sockets: Recv-Q = current accept queue length, Send-Q = configured max
$ nstat -az TcpExtListenOverflows TcpExtListenDrops     # or: netstat -s | grep -i listen
```

A non-zero and growing `ListenOverflows` means your server's accept loop (or the whole process) is not keeping
up. The client-side symptom is connect latency in multiples of the SYN retransmit schedule: **1 s, 3 s, 7 s,
15 s...** (initial RTO 1 s, doubling; RFC 6298). That staircase, visible as clustered latencies at 1.0 s and
3.0 s in a histogram, is a signature of dropped SYNs. `tcp_syn_retries` defaults to 6, so a connect to a
blackholed address with no application timeout takes about **127 s** (1+2+4+8+16+32+64) to fail.

### 3.3 Congestion control and slow start

TCP must not send faster than the network can carry or it collapses the network for everyone (this happened
in 1986 and is why Van Jacobson's congestion control exists). The sender maintains a **congestion window**
(`cwnd`, in bytes or segments) and can have at most `min(cwnd, receiver window)` unacknowledged bytes in
flight.

* **Slow start**: `cwnd` starts at the **initial window (IW)**. RFC 6928 raised it to **10 segments**
  (~14.6 KB with MSS 1460); Linux has used 10 since kernel 3.0. It increases by 1 MSS per ACK, which doubles
  `cwnd` each RTT, until it reaches `ssthresh` or a loss occurs.
* **Congestion avoidance**: grow linearly (Reno: +1 MSS per RTT; **CUBIC**, the Linux default since 2.6.19,
  grows as a cubic function of time since the last loss, RFC 8312 / 9438).
* **Loss reaction**: Reno/CUBIC treat loss as the congestion signal and cut `cwnd` multiplicatively (Reno
  halves; CUBIC backs off to about 0.7x). **BBR** (Cardwell et al., Google, 2016) instead estimates bottleneck
  bandwidth and minimum RTT and does not use loss as the primary signal; it can sustain throughput on lossy
  long paths where CUBIC collapses, but has had fairness problems with loss-based flows.

Consequences that change designs:

1. **A short transfer lives entirely in slow start.** With IW10 and MSS 1460, the number of RTTs to deliver B
   bytes (no loss, no window limit) is the smallest k with `10 * (2^k - 1) * 1460 >= B`:

| Payload | RTTs after handshake | At 100 ms RTT |
|---|---|---|
| 10 KB | 1 | 100 ms |
| 100 KB | 3 | 300 ms |
| 1 MB | 7 | 700 ms |
| 10 MB | 10 | 1.0 s |

   (These are produced by the Rust function in Section 12.1; real transfers add delayed-ACK effects and
   server-side pacing.) A 1 MB response on a *fresh* connection to a distant server is **7 RTTs of
   slow start, plus 3-4 of setup**. Bandwidth was irrelevant; latency dominated.
2. **The first flight is ~14.6 KB.** A TLS certificate chain of 4-6 KB plus headers consumes a large share of
   it. This is why certificate chain size and HTML above-the-fold size (the "14 KB rule") matter.
3. **Idle connections lose their window.** Linux's `tcp_slow_start_after_idle` (default 1) resets `cwnd` to IW
   after an idle period of about one RTO. A pooled keep-alive connection that sat idle for a few seconds is
   *not* a warm connection for large transfers. Long-lived bulk-transfer services often set it to 0.
4. **Loss costs throughput as 1/sqrt(p).** The Mathis et al. (1997) steady-state model for Reno-like TCP:

   `throughput <= (MSS / RTT) * (C / sqrt(p))`, with C about 1.22 and p the packet loss probability.

   With MSS 1460 B, RTT 100 ms: p = 0.01% gives ~14 Mbps; p = 1% gives ~1.4 Mbps. **A 1% loss rate on a
   100 ms path caps one Reno-like connection at about 1.4 Mbps regardless of link capacity.** (The formula is
   an approximation for loss-based control; CUBIC does somewhat better, BBR much better. Use it for
   orders of magnitude and for intuition about parallel connections and why loss matters more than bandwidth.)

### 3.4 Flow control, windows and the bandwidth-delay product

The receiver advertises a **receive window** (`rwnd`) in each ACK. The 16-bit field limits it to 64 KiB unless
**window scaling** (RFC 7323, negotiated in the SYN) is used, which allows up to 1 GiB.

For a path with bandwidth `B` bits/s and round-trip time `RTT`:

`BDP = B x RTT / 8` bytes = the amount of data that must be in flight to fill the pipe.

* 1 Gbps x 100 ms = **12.5 MB** in flight needed. 10 Gbps x 100 ms = 125 MB.
* Single-connection throughput is bounded by `window / RTT`. A 64 KiB window at 100 ms RTT yields
  **~5.2 Mbps**, on any link. At 1 ms (same datacenter), the same window yields ~524 Mbps.
* Linux autotunes socket buffers up to `net.ipv4.tcp_rmem` / `tcp_wmem` maxima (the default receive max is
  about 6 MB, approximate and version-dependent). To fill a 1 Gbps x 100 ms pipe with one flow you need
  both ends to allow ~12.5 MB or more, **and** congestion control that grows `cwnd` that far without loss.
* If an application sets `SO_RCVBUF`/`SO_SNDBUF` explicitly it **disables** autotuning for that socket. A
  frequent cause of "the transfer is slow only between regions".

Practical mitigations for long fat networks: increase buffer maxima, use BBR, use several parallel
connections or ranges (what download managers and multipart object-store clients do), or move the source
closer (CDN).

### 3.5 TIME_WAIT, ephemeral ports and the cost of short connections

The side that performs the **active close** (sends the first FIN) ends in TIME_WAIT for `2 x MSL`. Linux
hardcodes this to **60 s** (`TCP_TIMEWAIT_LEN`; it is not tunable). Reasons for TIME_WAIT: (1) if the final
ACK is lost, the peer retransmits its FIN and needs a reply; (2) old duplicate segments from the previous
incarnation of the 4-tuple must expire before the tuple is reused.

A **client** connecting out uses an **ephemeral port** from `net.ipv4.ip_local_port_range`, default
**32768-60999** on Linux (~28,232 ports). Ports can be reused across *different* destination (ip, port) pairs,
but for one client IP to a single server IP:port the 4-tuple space is just that range. If the client closes
first on each connection:

`max sustained new-connection rate = ports / 60 s` -> ~28,232 / 60 = **~470 new connections/s**.

Widening the range to 1024-65535 gives ~1,075/s. That is a ceiling for a single client IP talking to a
single backend address, no matter how fast the backend is. Typical victims: a service calling its database or
an internal API through one load balancer VIP without a connection pool; a load generator; a NAT gateway.

How it presents: `connect()` fails with `EADDRNOTAVAIL` ("Cannot assign requested address") while the server
is idle; `ss -s` shows tens of thousands of `timewait`; throughput plateaus at a suspiciously constant rate.

```
$ ss -s                                           # summary: estab, timewait counts
$ ss -tan state time-wait | wc -l                 # exact TIME_WAIT count
$ sysctl net.ipv4.ip_local_port_range
```

Mitigations, ranked by how good they are:

1. **Reuse connections** (keep-alive, pooling, multiplexing). Removes the problem and saves RTTs and CPU.
2. Let the **server** close first (it has few outgoing ports at stake, as every client has a different
   source address). HTTP servers commonly do this through keep-alive timeouts.
3. Spread over more 4-tuples: more server IPs/ports, more client source IPs (multiple NAT addresses).
4. `net.ipv4.tcp_tw_reuse` (client side, requires TCP timestamps) lets outgoing connects reuse a TIME_WAIT
   socket after 1 s. Kernel 4.19+ defaults it to 2 (enabled for loopback only); 1 enables it globally. It
   is safe because timestamps (PAWS) reject old segments.
5. **Never** use `tcp_tw_recycle`: it broke clients behind NAT (it assumed per-host timestamp monotonicity) and
   was removed in Linux 4.12. Lowering TIME_WAIT by "tuning" is not possible on Linux, and hacks like
   `SO_LINGER` with a zero timeout turn every close into an RST, which discards unsent data.

`SO_REUSEADDR` on a *listening* socket is different and useful: it lets a restarted server bind while old
connections of the previous process are in TIME_WAIT. Without it, a fast restart fails with "Address already in use".

### 3.6 Nagle's algorithm and delayed ACK

Nagle (RFC 896): if there is unacknowledged data in flight, buffer small writes until the ACK arrives or a
full segment accumulates. Delayed ACK (RFC 1122): a receiver may wait up to 500 ms (Linux uses ~40 ms in
the common case, up to 200 ms in some modes) to ACK, hoping to piggyback it on data. Combine them and a
**write-write-read** pattern stalls: the client writes a small header, then a small body; the second write
is held by Nagle until the first is ACKed; the server holds the ACK for ~40 ms waiting for more data. Result:
a consistent +40 ms (Linux) per request, p50 and p99 alike.

Fix: send each logical message in **one write** (use `writev` or build the buffer) and set `TCP_NODELAY`
(`set_nodelay(true)`) on latency-sensitive sockets. Almost every RPC and HTTP client library sets it by
default; the bug appears in hand-written protocol code, and in code that writes headers and body separately.
Nagle remains right for bulk interactive streams of tiny writes (e.g. a naive telnet-like protocol) where
packet count matters more than latency.

### 3.7 Head-of-line (HOL) blocking

TCP delivers bytes in order. If segment 5 is lost and segments 6-20 arrive, the kernel holds 6-20 until 5 is
retransmitted (at least one RTT, often an RTO of 200 ms+ minimum on Linux). The application sees nothing
during that time, **even for data that is logically independent**. This is exactly why HTTP/2 multiplexing
(many streams on one TCP connection) is *worse* than HTTP/1.1's 6 parallel connections under high loss: one
lost packet stalls all streams (Section 6.2).

### 3.8 Dead peers, keepalive and timeouts

TCP gives no notification when a peer vanishes silently (power loss, NAT mapping expiry, cable pulled). If you
are only waiting to read, you can wait forever. Layers of timeouts you must set explicitly:

| Timeout | Default (Linux) | Notes |
|---|---|---|
| Connect | ~127 s (`tcp_syn_retries=6`) | Always set an application connect timeout (1-3 s intra-region is typical). |
| Retransmission give-up | ~15 min (`tcp_retries2=15`, approx.) | A write to a dead peer can "succeed" for many minutes. |
| TCP keepalive | idle 7200 s, then probes (`tcp_keepalive_time`) | Too slow to be useful by default; set per socket (e.g., 30-60 s) for long-lived idle connections. |
| Read / request | none | You must set per-request deadlines. |
| `TCP_USER_TIMEOUT` | disabled | Bounds how long unacknowledged data may stay outstanding. |

Middleboxes impose idle timeouts on **flows**: AWS Application Load Balancer defaults to 60 s idle timeout,
AWS Network Load Balancer 350 s for TCP, many NAT gateways 5-15 minutes, Linux `conntrack` 5 days for
established flows (but firewalls differ). Any long-lived idle connection must send traffic (application
ping, WebSocket ping, TCP keepalive) **more often than the shortest idle timeout on the path**.

---

## 4. UDP and QUIC

### 4.1 UDP

UDP adds only ports, length and a checksum (8-byte header). Use it when you need: small independent messages
(DNS), tolerance of loss in exchange for latency (voice, games, telemetry), multicast, or when you are building
your own transport (QUIC). Costs: **you** implement reliability, ordering, congestion control, and flow
control, or you accept their absence. A UDP sender that ignores congestion is a hazard to others; a UDP
service that replies with more bytes than it received is a **reflection/amplification** weapon. The 2018
memcached-over-UDP attacks (amplification factors up to ~50,000x, peaking at 1.35 Tbps against GitHub) are
the canonical case; the lesson is to never expose UDP services that answer unauthenticated requests with
larger responses.

MTU matters more for UDP: if a datagram exceeds the path MTU it is fragmented (or dropped if DF is set);
fragments are lost together if any fragment is lost, so applications keep UDP payloads under ~1,200-1,400 bytes.

### 4.2 QUIC and HTTP/3, conceptually

QUIC (RFC 9000, 2021) is a transport implemented **in user space over UDP**, with TLS 1.3 built in
(RFC 9001). HTTP/3 (RFC 9114) is HTTP semantics mapped onto QUIC streams. What it changes:

* **Combined handshake**: transport and crypto in 1 RTT; 0-RTT on resumption (replayable, so only for
  idempotent requests).
* **Independent streams**: loss on one stream does not stall others. Loss recovery is per packet number
  space; no TCP-style HOL blocking at the transport layer.
* **Connection IDs**: a connection survives a client IP change (Wi-Fi to cellular) because it is not
  identified by the 4-tuple. This is "connection migration".
* **Always encrypted**, including most transport headers; middleboxes cannot ossify the protocol as they did TCP.
* **Anti-amplification**: a server may send at most 3x the bytes it received until the client's address is
  validated. Initial client packets are padded to at least 1,200 bytes.
* Congestion control is pluggable per implementation (Reno, CUBIC, BBR).

Costs and limits: higher CPU per byte than kernel TCP with offloads (approximately 1.5-3x in early
deployments; improving; measure), UDP is rate-limited or blocked on some enterprise networks (so clients race
or fall back to TCP; servers advertise HTTP/3 with an `Alt-Svc: h3=":443"` header or the HTTPS DNS record),
and load balancers must route by connection ID for migration to work. Gains are largest on lossy, high-RTT
mobile paths; on a clean datacenter link, HTTP/3 is not faster than HTTP/2.

---

## 5. TLS: handshake cost, resumption and termination

### 5.1 Costs

* **Latency**: TLS 1.2 full handshake = 2 RTT after TCP; **TLS 1.3 (RFC 8446) = 1 RTT**; resumption in 1.3
  uses a pre-shared key from a session ticket and may send **0-RTT early data**, which is replayable (an
  attacker can resend the same encrypted request), so servers must accept it only for idempotent requests.
* **CPU**: a full handshake costs one asymmetric signature on the server (RSA-2048 sign is roughly 0.5-1.5 ms
  of one core on modern hardware, ECDSA P-256 roughly 10x cheaper; approximate, run `openssl speed` to measure)
  plus a key exchange (X25519 is cheap, tens of microseconds). A server doing 5,000 full handshakes/s with RSA
  needs several cores for handshakes alone. Bulk encryption (AES-GCM with AES-NI) is multi-GB/s per core and
  rarely the bottleneck.
* **Bytes**: certificate chain 2-6 KB, which counts against the ~14.6 KB initial window.
* **Memory**: per-connection TLS state, tens of KB, matters at millions of connections.

### 5.2 Resumption and where to terminate

* **Session tickets** (RFC 5077 in TLS 1.2; PSK tickets in 1.3): the server encrypts session state into a
  ticket the client stores; stateless on the server but all servers behind a VIP must share ticket keys (and
  rotate them, since a leaked ticket key breaks forward secrecy for sessions it protects).
* **Session IDs**: server-side cache; poor fit behind a load balancer unless sticky or shared.
* **OCSP stapling**: the server attaches a signed revocation status so the client need not make its own
  blocking request to the CA.

| Termination point | Strengths | Weaknesses | Choose when |
|---|---|---|---|
| At the CDN/edge | Handshake RTT is to a nearby PoP (10-30 ms, not 150 ms); offloads CPU | Traffic edge-to-origin is a second TLS leg; the CDN sees plaintext | Public web; the default |
| At the load balancer, plain HTTP behind | Central cert management, L7 routing, cheap backends | Plaintext inside the VPC; the LB is a TLS CPU hotspot | Trusted network, compliance permitting |
| LB re-encrypts to backends | Encrypted end to end on the wire | Double handshake cost (mitigated by pooled backend connections) | Regulated data, zero-trust networks |
| Passthrough (L4) | LB never sees keys; end-to-end | No L7 routing, no header inspection; SNI-only routing | mTLS to the app; non-HTTP protocols |
| mTLS in a service mesh sidecar | Identity per service, uniform encryption | Extra hop and CPU per call; operational complexity | Large microservice estates with security requirements |

The trade-off is almost always: **terminate close to the user, re-use long-lived pooled connections behind
it.**

---

## 6. HTTP: 1.1, 2, 3, keep-alive and pooling

### 6.1 HTTP/1.1 (RFC 9110 semantics, RFC 9112 syntax)

* Text protocol, one in-flight request per connection. Persistent connections are the default since 1.1
  (`Connection: keep-alive` is implicit; `Connection: close` opts out). Pipelining exists on paper and is
  disabled everywhere in practice (response order is forced, so it has HOL blocking, and proxies broke it).
* Browsers open up to **6 connections per origin** to parallelize. This led to "domain sharding", an
  anti-pattern under HTTP/2.
* Message framing: `Content-Length` or `Transfer-Encoding: chunked`. A client or proxy that disagrees with the
  server about where a message ends enables **request smuggling** (CL.TE / TE.CL). Reject ambiguous requests
  (both headers) at the edge.
* Headers are repeated uncompressed on every request: cookies of 1-2 KB per request add up, and exceed the
  initial congestion window quickly on uploads.

### 6.2 HTTP/2 (RFC 9113)

* **Binary framing, multiplexed streams** on one connection, so no need for 6 connections. Servers advertise
  `SETTINGS_MAX_CONCURRENT_STREAMS` (RFC recommends at least 100; common defaults are 100-250).
* **HPACK** header compression (RFC 7541) with a stateful dynamic table, usually reducing repeated headers
  to a few bytes.
* Stream and connection-level **flow control** (default 65,535-byte stream window, a classic cause of slow
  transfers if not raised; implementations raise it with WINDOW_UPDATE and SETTINGS).
* **Still on TCP**: one loss event stalls every stream (Section 3.7). At ~1-2% loss, HTTP/2 can do worse than
  several HTTP/1.1 connections.
* Server push was specified but is effectively dead (Chrome removed support in 2022-2023); do not design with it.
* New failure modes: one TCP connection carries everything, so a single load balancer decision pins a client to
  one backend for hours, defeating per-request balancing (use L7 balancing, which opens a stream per request to
  possibly different backends). Attack surface: **HTTP/2 Rapid Reset** (CVE-2023-44487, Oct 2023) abused
  stream creation and immediate cancellation to generate record request rates (hundreds of millions of rps)
  at very low cost.

### 6.3 Comparison

| | HTTP/1.1 | HTTP/2 | HTTP/3 |
|---|---|---|---|
| Transport | TCP | TCP | QUIC (UDP) |
| Concurrency per connection | 1 request | many streams | many streams |
| HOL blocking | per connection (app layer) | TCP layer | none across streams |
| Header compression | none | HPACK | QPACK (RFC 9204) |
| Handshake (fresh, HTTPS) | 3-4 RTT | 3-4 RTT | 2 RTT (1 resumed 0-RTT) |
| Best when | simple, internal, debuggable; few requests | many small assets over decent links | lossy/mobile/long-RTT clients |
| Avoid when | many parallel small requests to one origin | high-loss links; connections pinned to one LB target | UDP blocked; CPU-bound edge; clean LAN |

For **service-to-service traffic inside a datacenter**, RTT is ~0.2 ms and loss ~0: HTTP/1.1 with a good pool
is usually fine; HTTP/2 (gRPC) helps through multiplexing and fewer connections, not through lower RTT.

### 6.4 Keep-alive: what it saves and how it fails

Per-request cost of a **fresh** HTTPS connection at RTT `r` (TLS 1.3): 2r extra before the request, plus
slow-start restart, plus server accept and handshake CPU (a few hundred microseconds to over a millisecond),
plus a TIME_WAIT socket on whichever side closes first. Keep-alive removes all of it. In a typical lab with
`sdm load http --keepalive off` versus `on` against a local `sdm backend`, you will see a modest difference
on loopback (RTT near 0), and a large one once `sdm proxy` injects 20-50 ms of latency (Lab on connection cost).

Keep-alive failure modes:

1. **Idle timeout mismatch (the classic 502).** Let the client/LB idle timeout be `T_c` and the server's be
   `T_s`. If `T_s < T_c`, the server closes at time `T_s`; the LB/client does not know, reuses the connection
   at some time `> T_s`, the server's kernel answers with RST, and the user gets an error (502/503 from the LB).
   The window is a race: it can also happen when `T_s` is slightly *greater*, if the FIN crosses the request
   on the wire. Rule: **server idle timeout > client/LB idle timeout** (e.g., AWS ALB default idle timeout 60 s
   with a Node.js server whose `keepAliveTimeout` defaults to 5 s yields intermittent 502s until the Node
   timeout is raised above 60 s). Clients should also retry *idempotent* requests once on a reused-connection
   failure (the Rust pool in Section 12.2).
2. **Non-idempotent retry hazard.** If a POST on a reused connection fails after the bytes were sent, you do not
   know whether the server processed it. Retry only with idempotency keys (a module 05 topic).
3. **Connection skew behind L4 load balancers.** Long-lived connections stick to the backend chosen at connect
   time; after a deploy or scale-out, old backends keep their connections and new ones get none. Mitigations:
   max connection age with jitter (e.g., close after 5-10 minutes +/- 20%), HTTP/2 `GOAWAY`, L7 balancing.
4. **Pool leaks.** Not reading the response body to completion (or not releasing the connection) leaks the
   connection; the pool exhausts and every request waits. Symptom: latency becomes `pool_wait`, with
   the backend idle.
5. **Stale slow-start window** (Section 3.3, point 3).

### 6.5 Connection pool sizing

By Little's law (module on queueing), the number of connections in use is `N = lambda x W`: request rate times
mean time a request holds a connection. 2,000 rps x 25 ms = **50 connections**. Size the pool for peak `lambda`
and p99-ish `W` plus headroom (e.g., 2x), and set a **bounded wait for a pool slot** with its own timeout, so
overload becomes fast errors, not unbounded queues. Too small: requests queue in the client (hidden latency).
Too large: you overload the backend (database connection counts are the best-known case; Postgres processes
are expensive: module 04) and, multiplied by the number of client instances, exhaust backend fd/memory
limits. **Pool size x number of instances** is the number the server sees.

Idle policy: cap idle connections, expire idle connections **before** the server's idle timeout (reuse
the "client < server" rule), and send a health check only when cheap.

---

## 7. DNS

### 7.1 Resolution path

```mermaid
sequenceDiagram
    participant App as App (stub resolver)
    participant R as Recursive resolver (ISP, 8.8.8.8, VPC)
    participant Root as Root servers
    participant TLD as .com TLD servers
    participant Auth as Authoritative NS
    App->>R: A news.example.com?
    Note over R: cache miss
    R->>Root: A news.example.com?
    Root-->>R: referral: .com NS
    R->>TLD: A news.example.com?
    TLD-->>R: referral: example.com NS
    R->>Auth: A news.example.com?
    Auth-->>R: A 203.0.113.10, TTL 300
    R-->>App: A 203.0.113.10, TTL 300 (cached for 300 s)
```

Facts you should be able to state cold:

* The app talks to a **recursive resolver**; the resolver does the iteration and **caches** each answer for its
  TTL (including NS records and referrals, so most lookups skip root and TLD).
* A cold lookup is 3-4 sequential round trips from the resolver; warm lookups are one RTT to the resolver
  (often 1-30 ms) or zero if the OS or app caches.
* Transport: UDP port 53 by default, falling back to TCP when the response is truncated (TC bit) or large
  (EDNS0, RFC 6891, lets responses exceed the original 512-byte limit; 1,232 bytes is the recommended safe
  ceiling to avoid fragmentation). DNS over TLS/HTTPS exist for privacy.
* **TTL** is a *maximum* freshness hint from the authority; the recursive decrements it as it ages in cache.
  `dig` showing a TTL counting down on repeated queries is how you see that you are hitting a cache.
* **Negative caching** (RFC 2308): NXDOMAIN and NODATA are cached for the SOA `MINIMUM`/negative TTL. If you
  look up a name before creating it, it can stay "nonexistent" for up to that negative TTL after you create it.
* A CNAME cannot coexist with other records at the same name, so it cannot sit at the zone apex
  (`example.com`). Providers offer ALIAS/ANAME/flattening to work around this.
* Resolvers return A/AAAA record sets in **rotated order**; clients usually try the first. This is
  DNS round-robin load distribution: it has no health checking, no weighting, and uneven client behaviour.
* **Happy Eyeballs** (RFC 8305): clients race IPv6 and IPv4 connection attempts.

### 7.2 TTL, caching and failover reality

You can lower a TTL at the authority, but you cannot recall answers already cached. The worst-case staleness
after a change is **old TTL** (resolvers that cached just before the change), not the new one. Hence the
procedure: *lower the TTL well before the change (at least one old-TTL in advance), make the change, wait,
then raise it again.*

Reality checks (all approximate in how much, certain in that they happen):

* Some resolvers and middleboxes enforce a **minimum TTL** (e.g., 30-60 s or more) and some ignore low TTLs.
* Applications cache beyond DNS: the JVM caches successful lookups (30 s by default without a security
  manager, forever with one, controlled by `networkaddress.cache.ttl`); long-lived pooled connections never
  re-resolve at all; some HTTP clients resolve once at startup. **Pooled connections plus DNS-based failover
  means failover only happens when the connection breaks.** Add max connection age.
* DNS failover = health-checked records with a low TTL (e.g., 30-60 s) at the authority. Recovery time =
  detection time + TTL + client caching, typically 1-5 minutes in practice. That is fine for regional
  failover, wrong for sub-10-second requirements (use anycast or a load balancer with a stable IP instead).
* Lower TTLs raise authoritative query load (queries ~ 1/TTL per resolver) and make DNS a more critical
  dependency: a 30 s TTL means an authority outage becomes user-visible within a minute.

### 7.3 GeoDNS and traffic steering

An authoritative server can return different answers by the **resolver's** source address (it does not see the
user). Mismatch happens when users use a distant public resolver. **EDNS Client Subnet** (RFC 7871) passes
a truncated client prefix to the authority to fix this, at a privacy cost and with fragmented caching (one
cache entry per prefix). Alternatives: latency-based routing from measured data, weighted records for gradual
migrations (e.g., 5% to a new region), and **anycast** (Section 11), which removes the resolver dependence.

### 7.4 DNS failure modes

| Failure | Presents as | Cause | Mitigation |
|---|---|---|---|
| Authority down or unreachable | Intermittent total outage that begins as TTLs expire | Single provider, DDoS (Dyn, Oct 2016) | Two independent providers; adequate TTL (>= 5 min) for stable records; serve-stale in resolvers |
| Resolver slow or down | `getaddrinfo` stalls of 5 s (the default resolv.conf timeout) or multiples | Overloaded VPC resolver, packet loss | Local caching (e.g., node-local cache); set `timeout`/`attempts`; multiple resolvers |
| Search-path amplification | Each lookup becomes 3-6 queries ("ndots:5" in Kubernetes pods) | `search` domains plus ndots | Use FQDNs with trailing dot; lower ndots |
| Linux conntrack race on UDP DNS | Sporadic 5 s DNS delays in containers | Parallel A and AAAA queries sharing a socket tuple racing in conntrack (a known Kubernetes-era issue) | node-local DNS cache; `single-request-reopen` option |
| Stale record after cutover | Part of traffic goes to old IP | TTL, app caching, pooled connections | Pre-lowered TTL; keep old target alive until traffic drains |
| Control-plane coupled to DNS | Cannot repair because tools need DNS | Facebook outage, 4 Oct 2021: a backbone configuration change withdrew BGP routes and, because their authoritative DNS servers withdrew themselves when the data centers looked unreachable, the names vanished too | Out-of-band access; do not let the repair path depend on what is broken |

---

## 8. Proxies, reverse proxies and load balancers at the protocol level

* **Forward proxy**: acts for clients (egress filtering, caching, anonymity). **Reverse proxy**: acts for
  servers (TLS termination, routing, caching, compression, rate limiting, WAF). A load balancer is a reverse
  proxy that picks among backends (the algorithms are module 03's subject).
* **L4 (TCP) proxy** forwards bytes or connections without understanding HTTP: fast, protocol-agnostic,
  preserves end-to-end TLS in passthrough mode. **L7 (HTTP) proxy** parses requests: can route by path/header,
  retry, rewrite, cache, apply per-request balancing, and multiplex many client requests onto few backend
  connections. It costs more CPU and adds its own parsing bugs and limits (header size, timeouts).
* **What the backend loses**: the client IP. It sees the proxy. Preserve it with `X-Forwarded-For` (a list,
  appended by each hop; only trust the entries added by your own proxies, counting from the right) or
  `Forwarded` (RFC 7239), or with the **PROXY protocol** (HAProxy; v1 text, v2 binary) at L4. Trusting a
  client-supplied `X-Forwarded-For` is a well-known spoofing bug for rate limiting and audit logs.
* **Hop-by-hop headers** (`Connection`, `Keep-Alive`, `Transfer-Encoding`, `Upgrade`...) apply to one
  connection and must not be forwarded blindly; WebSocket proxying requires explicitly passing `Upgrade`.
* **Timeouts are per hop**, and the whole chain needs a consistent ordering: client < LB < app < downstream
  (each inner timeout shorter than the outer one, so inner layers fail first and the outer can return a clean
  error, and so retries do not multiply wait time). A LB with a 60 s timeout in front of an app with a 120 s
  downstream timeout produces zombie work after the client has gone.
* **Each proxy is a failure domain and a latency hop**: ~0.1-1 ms added in a datacenter. A chain of 5
  (CDN, WAF, LB, ingress, sidecar) has 5 sets of connection pools, 5 idle timeouts and 5 places to mis-set
  header limits.
* **Retries multiply load**: if two layers each retry 3 times, a failing backend sees up to 9x traffic
  (module 06).

---

## 9. CDN and HTTP caching

### 9.1 What a CDN is

A geographically distributed set of reverse-proxy caches (points of presence, PoPs) that terminate TLS near
users, cache responses, and fetch misses from your **origin** over warmed, persistent connections. Benefits:
lower user RTT (hit served from 10-30 ms away), origin offload, DDoS absorption, and connection reuse to origin.

```mermaid
flowchart LR
    U1[User EU] --> E1[Edge PoP Frankfurt]
    U2[User US] --> E2[Edge PoP Virginia]
    U3[User APAC] --> E3[Edge PoP Singapore]
    E1 -- miss --> SH[Origin shield / tier-2 cache]
    E2 -- miss --> SH
    E3 -- miss --> SH
    SH -- miss --> O[(Origin)]
```

### 9.2 Cache semantics that you must know exactly (RFC 9111)

* `Cache-Control: max-age=N` freshness for all caches; **`s-maxage=N`** for shared caches (CDN) only, overriding
  max-age there. `public`/`private` (private = browser only, never a CDN). `no-store` = do not store at all;
  **`no-cache` means "store but revalidate before use"**, a common confusion.
* **Validation**: `ETag` + `If-None-Match`, or `Last-Modified` + `If-Modified-Since`; a `304 Not Modified`
  costs 1 RTT but no body.
* **`stale-while-revalidate`** and **`stale-if-error`** (RFC 5861): serve stale while refreshing in the
  background / when the origin errors. `stale-if-error` is a cheap origin-outage shield.
* **`Vary`**: the response depends on request headers; the cache stores one variant per distinct value.
  `Vary: Accept-Encoding` is fine if normalized to 2-3 values. `Vary: Cookie` or `Vary: User-Agent`
  effectively disables shared caching (millions of variants).
* **Cache key** = (normalized) method + host + path + selected query parameters + selected Vary headers.
  Fragmentation (identical content, different keys) is the most common way to get a low hit ratio:
  tracking parameters (`utm_*`), parameter ordering, case differences, trailing slashes, cookies in the key.

### 9.3 Hit ratio arithmetic

If edge hit ratio is `h`, origin request rate = `(1 - h) x total rps`. Going from 95% to 99% **divides origin
load by 5**; from 99% to 99.9% by 10. 50,000 rps at the edge at 98% hit = 1,000 rps at origin. Distinguish
**request hit ratio** from **byte hit ratio** (a few large videos dominate bytes while thousands of small
JSON files dominate requests). With many PoPs, each PoP's cache is cold and separate: `P` PoPs each missing
once for an object = `P` origin fetches per object per TTL, which the origin shield reduces to ~1.

### 9.4 Operations: TTL, purge, shield, stampede

| Concern | Mechanisms | Trade-off |
|---|---|---|
| Freshness | Short TTL (seconds) vs long TTL + purge | Short TTL = more origin load, simpler correctness; long TTL + purge = higher hit ratio, depends on purge reliability |
| Purge | By URL, by tag (**surrogate keys**, e.g., Fastly's `Surrogate-Key`), by prefix, soft purge (mark stale) | Propagation takes seconds to tens of seconds globally (approximate; vendor-dependent); never rely on purge for correctness, only for freshness |
| Versioned URLs | `/app.3f9a1c.js` with `max-age=31536000, immutable` | Best caching; requires build pipeline; HTML itself must stay short-TTL |
| Origin shield | Designate one PoP/tier as the only one that talks to origin (CloudFront Origin Shield, Cloudflare Tiered Cache, Fastly shielding) | Adds a hop on misses; raises hit ratio; concentrates load on one location |
| Request coalescing | Hold concurrent misses for one key behind one origin fetch (nginx `proxy_cache_lock on`) | Followers wait; set a timeout so a hung origin fetch does not block all |
| Stampede on expiry | `stale-while-revalidate`, `proxy_cache_use_stale updating`, jittered TTLs | Serves slightly stale data |
| Negative caching | Cache 404/5xx briefly (5-30 s) | Protects origin from bad-URL floods; can prolong an outage if too long |

Failure modes: **cache poisoning** (an unkeyed header influences the response, e.g., `X-Forwarded-Host`
reflected into links, then cached for everyone); **private data cached publicly** (missing `Cache-Control: private`
on a personalized response, and `Vary` omitted); **purge storm** (purging "everything" sends 100% of traffic to
origin at once: a self-inflicted outage); **cold start** after a new PoP or region.

### 9.5 What cannot be cached, and what you do instead

Personalized pages, authenticated APIs, and writes. Patterns: cache the **shell** and fetch personalization
by API; edge-side includes; cache with a user-bucket key (never per-user at the CDN); push computation to the
edge. A news site (the project) is the easy case: mostly anonymous, read-heavy, with a hot head (the front
page and top stories take most traffic) and a long tail.

---

## 10. Real-time delivery: long polling, SSE, WebSockets

| | Long polling | Server-Sent Events (SSE) | WebSocket (RFC 6455) |
|---|---|---|---|
| Direction | server to client by repeated requests | server to client, one stream | bidirectional |
| Transport | plain HTTP; each response ends the request | HTTP, `Content-Type: text/event-stream`, kept open | HTTP/1.1 `Upgrade` then framed protocol over the same TCP connection |
| Reconnect | client re-requests | built into `EventSource`; `Last-Event-ID` resumes | you implement it, including resume and backoff |
| Proxy/CDN friendliness | best | good if buffering disabled | needs `Upgrade` support, long idle timeouts |
| Overhead per message | full HTTP headers per poll | tiny | 2-14 bytes of framing |
| Choose when | firewalls hostile, low event rate | feeds, dashboards, notifications (one-way) | chat, games, collaborative editing |
| Avoid when | high rate (header overhead, thundering) | you need client-to-server streaming | one-way updates that SSE covers; HTTP/2 multiplexing is wanted (WebSocket over HTTP/2 is possible by RFC 8441 but less commonly deployed) |

Costs and limits at scale:

* **One connection per client, held open**: the constraint is file descriptors, kernel socket memory (very
  roughly 3-10 KB/connection kernel side, plus application buffers; measure) and the event loop, not CPU
  (the "C10K" problem, Kegel 1999, solved by `epoll`-style readiness APIs; one commodity server can hold
  hundreds of thousands to ~1M idle connections when tuned). Ephemeral ports limit *clients and load
  generators*, not servers; but a proxy in front of a WebSocket tier faces them (each proxied connection uses a
  port toward the backend).
* **Heartbeats**: send a ping more often than the shortest idle timeout on the path (Section 3.8), typically
  every 20-30 s; also detect dead peers (no pong within N s).
* **Reconnect storms**: when a server, LB or region restarts, **N clients reconnect at once**. With 1M clients
  and a server that can complete 20,000 handshakes/s, un-jittered reconnection takes 50 s of saturation, during
  which retries pile on. Use exponential backoff with **full jitter** (Section 12.4) and connection-draining
  deploys (close connections gradually).
* **Fan-out**: delivering one event to 1M subscribers is a pub/sub design problem (module on messaging), not a
  socket problem. A stateless gateway tier holding connections subscribes to a broker.
* **Statefulness**: connections pin clients to nodes; routing a message to "user X's connection" needs a
  presence/routing table (a lookup the project of the chat module revisits).
* **SSE/long-poll through proxies**: disable response buffering (`proxy_buffering off` in nginx, or send
  `X-Accel-Buffering: no`), or events appear in bursts.

---

## 11. MTU, NAT and anycast

### 11.1 MTU and fragmentation

Ethernet MTU is **1,500 bytes**; IPv4+TCP headers use 40 (no options), leaving **MSS 1,460**; with TCP timestamps
the usable payload is 1,448. IPv6 requires at least 1,280. AWS VPC supports jumbo frames (9,001 bytes) within
a VPC, but traffic leaving the VPC or crossing peering/VPN is usually limited to 1,500 or less. Tunnels
(VPN, VXLAN, GRE, IPsec) add headers and shrink the effective MTU (VXLAN: ~50 bytes).

**Path MTU Discovery** relies on routers sending ICMP "fragmentation needed" for packets with the DF bit set.
Firewalls that drop all ICMP create **PMTU black holes**: small packets (handshake, SSH login) work; large
packets (TLS certificate, big responses) hang. Symptom: connection establishes and then stalls on the first
large payload. Debug with `ping -M do -s 1472 host` (1472 + 28 = 1500). Mitigations: allow ICMP type 3 code 4
(IPv4) / "Packet Too Big" (IPv6), **MSS clamping** at the gateway, `tcp_mtu_probing=1`.

### 11.2 NAT

NAT rewrites source (SNAT/masquerade) or destination (DNAT) addresses and ports and keeps a **per-flow
translation table** (conntrack). Consequences for system design:

* **Port exhaustion at the NAT**: all clients behind one public IP share its ~64K ports *per destination
  (ip, port)*. A NAT gateway to one hot destination (e.g., your payment provider's API) is limited to about
  64K concurrent flows; AWS NAT Gateway documents 55,000 simultaneous connections to each unique destination.
  Symptoms: sporadic connect failures and drops (`ErrorPortAllocation` metric in AWS), growing with connection
  churn. Fix: connection reuse, more NAT IPs, or private endpoints.
* **Idle mappings expire**: after the NAT idle timeout the mapping is dropped silently and the next packet
  from the server never reaches the client (or the client's gets RST/blackholed). Use keepalives
  (Section 3.8).
* **Conntrack table limits**: a Linux gateway or Kubernetes node has `nf_conntrack_max`; when `nf_conntrack: table full, dropping packet`
  appears in `dmesg`, new flows are dropped. UDP DNS to a single resolver is a classic way to fill it.
* **NAT hides clients**: you cannot rate limit or geolocate by IP alone when a carrier-grade NAT puts thousands
  of users behind a single address; and inbound connections need port forwarding or a relay (WebRTC uses
  STUN/TURN/ICE for that reason).
* Not a security boundary on its own, and IPv6 reduces the need for it.

### 11.3 Anycast

**Anycast** announces the same IP prefix from many locations via BGP; routers send each packet toward the
topologically closest announcement. DNS root servers (13 letters, hundreds of anycast instances), public
resolvers (1.1.1.1, 8.8.8.8) and CDNs use it. Properties: automatic nearest-site routing without DNS tricks,
failover in seconds to minutes as BGP withdraws a failing site (faster than DNS TTL), and DDoS dilution
across all sites.

Limits: BGP chooses by AS-path, **not latency**, so "closest" can be suboptimal; a routing change mid-connection
can move packets to another site, resetting long TCP connections (mitigated by short-lived connections, by
QUIC connection IDs, or by tunnelling between sites; stateless protocols like DNS over UDP are ideal); and you
need your own ASN and prefix (or a provider's network). Contrast with **GeoDNS** (steer by resolver location,
bounded by TTL) and **L4/L7 load balancers** (a stable VIP in one region).

---

## 12. Rust examples

All snippets are std-only and were compiled with `rustc --edition 2024`.

### 12.1 Slow start, BDP, window limits and the Mathis bound

```rust
/// Number of round trips (after the handshake) to deliver `bytes` with slow start only,
/// assuming no loss, no receiver-window limit, cwnd counted in segments.
fn slow_start_rtts(bytes: u64, mss: u64, init_cwnd: u64) -> u32 {
    let segments = bytes.div_ceil(mss);
    let (mut sent, mut cwnd, mut rtts) = (0u64, init_cwnd, 0u32);
    while sent < segments {
        sent += cwnd;
        cwnd *= 2;
        rtts += 1;
    }
    rtts
}

/// Bandwidth-delay product in bytes.
fn bdp_bytes(bits_per_sec: f64, rtt_secs: f64) -> f64 {
    bits_per_sec * rtt_secs / 8.0
}

/// Max throughput (bits/s) of one connection limited by its window.
fn window_limited_bps(window_bytes: f64, rtt_secs: f64) -> f64 {
    window_bytes * 8.0 / rtt_secs
}

/// Mathis et al. (1997) steady-state estimate for Reno-like TCP: MSS/RTT * C/sqrt(p).
fn mathis_bps(mss: f64, rtt_secs: f64, loss: f64) -> f64 {
    const C: f64 = 1.22;
    mss * 8.0 / rtt_secs * C / loss.sqrt()
}

fn main() {
    for kb in [10u64, 100, 1000, 10_000] {
        println!("{kb:>6} KB: {} RTTs", slow_start_rtts(kb * 1000, 1460, 10));
    }
    println!("BDP 1Gbps x 100ms = {:.1} MB", bdp_bytes(1e9, 0.1) / 1e6);
    println!("64KiB window @100ms = {:.2} Mbps", window_limited_bps(65535.0, 0.1) / 1e6);
    println!("Mathis p=1e-4: {:.1} Mbps", mathis_bps(1460.0, 0.1, 1e-4) / 1e6);
    println!("Mathis p=1e-2: {:.2} Mbps", mathis_bps(1460.0, 0.1, 1e-2) / 1e6);
}
```

Output: 1, 3, 7, 10 RTTs; 12.5 MB; 5.24 Mbps; 14.2 Mbps; 1.42 Mbps. The model ignores delayed ACKs, pacing and
loss during slow start; use it to predict, then check against `sdm load` through `sdm proxy` with injected latency.

### 12.2 A small keep-alive connection pool with safe retry

This is a teaching skeleton, not a production client: it does not frame response bodies, which a real
pool must do before returning a connection (otherwise the next request reads the previous response's leftovers).

```rust
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Idle {
    stream: TcpStream,
    since: Instant,
}

/// A deliberately small pool: bounded idle list, idle expiry shorter than the
/// server's keep-alive timeout, no health-check I/O on checkout.
struct Pool {
    addr: String,
    idle: Mutex<VecDeque<Idle>>,
    max_idle: usize,
    max_idle_age: Duration,
}

impl Pool {
    fn new(addr: &str, max_idle: usize, max_idle_age: Duration) -> Self {
        Pool { addr: addr.to_string(), idle: Mutex::new(VecDeque::new()), max_idle, max_idle_age }
    }

    fn checkout(&self) -> io::Result<(TcpStream, bool)> {
        let mut q = self.idle.lock().unwrap();
        // Most-recently-used first: keeps a small hot set, lets the tail expire.
        while let Some(c) = q.pop_back() {
            if c.since.elapsed() < self.max_idle_age {
                return Ok((c.stream, true));
            }
        }
        drop(q);
        let sa = self.addr.to_socket_addrs()?.next().ok_or(io::ErrorKind::NotFound)?;
        let s = TcpStream::connect_timeout(&sa, Duration::from_secs(1))?;
        s.set_nodelay(true)?;
        Ok((s, false))
    }

    fn checkin(&self, stream: TcpStream) {
        let mut q = self.idle.lock().unwrap();
        if q.len() < self.max_idle {
            q.push_back(Idle { stream, since: Instant::now() });
        } // else: dropped, which closes the socket
    }
}

/// Send a GET and read until the headers end, returning the status code.
/// Real code must also frame the body (Content-Length / chunked) before check-in.
fn get_status(s: &mut TcpStream, host: &str, path: &str) -> io::Result<u16> {
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n");
    s.write_all(req.as_bytes())?; // one write per message
    let mut buf = [0u8; 512];
    let n = s.read(&mut buf)?;
    if n == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let line = std::str::from_utf8(&buf[..n]).map_err(|_| io::ErrorKind::InvalidData)?;
    line.split(' ').nth(1).and_then(|c| c.parse().ok()).ok_or_else(|| io::ErrorKind::InvalidData.into())
}

fn request_idempotent(pool: &Pool, host: &str, path: &str) -> io::Result<u16> {
    let (mut s, reused) = pool.checkout()?;
    match get_status(&mut s, host, path) {
        Ok(c) => { pool.checkin(s); Ok(c) }
        // A reused connection may have been closed by the peer while idle:
        // retry exactly once on a fresh connection, and only because GET is idempotent.
        Err(_) if reused => {
            drop(s);
            let (mut s2, _) = pool.checkout()?;
            let c = get_status(&mut s2, host, path)?;
            pool.checkin(s2);
            Ok(c)
        }
        Err(e) => Err(e),
    }
}

fn main() {
    let pool = Pool::new("127.0.0.1:9", 4, Duration::from_secs(30));
    println!("{:?}", request_idempotent(&pool, "localhost", "/").is_err());
}
```

Note the retry's second `checkout` may itself return another stale idle connection; production pools retry
on a connection known to be fresh, or loop with a bound. Note that the request is built in a `String` and sent with one `write_all`:
`write!` directly on an unbuffered `TcpStream` issues one syscall per formatted fragment, which means
several small packets (and the Nagle problem of Section 3.6 if `TCP_NODELAY` is off).

### 12.3 CDN cache-key normalization

```rust
/// Normalize a request into a CDN cache key: lowercase host, drop tracking params,
/// sort the remaining params, and fold in only the Vary headers that matter.
fn cache_key(host: &str, path: &str, query: &str, accept_encoding: &str) -> String {
    const IGNORED: [&str; 4] = ["utm_source", "utm_medium", "utm_campaign", "fbclid"];
    let mut params: Vec<&str> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .filter(|p| !IGNORED.contains(&p.split('=').next().unwrap_or("")))
        .collect();
    params.sort_unstable();
    // Collapse Accept-Encoding to the 3 variants we store, not the raw header string.
    let enc = if accept_encoding.contains("br") { "br" }
        else if accept_encoding.contains("gzip") { "gzip" } else { "identity" };
    format!("{}{}?{}#{}", host.to_ascii_lowercase(), path, params.join("&"), enc)
}

fn main() {
    let a = cache_key("News.Example.com", "/a", "b=2&utm_source=x&a=1", "gzip, deflate, br");
    let b = cache_key("news.example.com", "/a", "a=1&b=2&fbclid=zz", "br;q=1.0");
    assert_eq!(a, b);
    println!("{a}");
}
```

Both requests collapse to `news.example.com/a?a=1&b=2#br`: one cache entry instead of two. (Real normalization
also handles percent-encoding case, repeated parameters, and respects an allowlist rather than a denylist when
the origin's behaviour is unknown: an allowlist of parameters that change the response is safer.)

### 12.4 Reconnect backoff with full jitter

```rust
/// Full-jitter exponential backoff (delay uniform in [0, min(cap, base * 2^attempt)]).
/// Tiny xorshift PRNG so the example is std-only and deterministic.
struct Rng(u64);
impl Rng {
    fn next_f64(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn backoff_ms(rng: &mut Rng, attempt: u32, base_ms: f64, cap_ms: f64) -> f64 {
    let ceiling = (base_ms * 2f64.powi(attempt as i32)).min(cap_ms);
    rng.next_f64() * ceiling
}

fn main() {
    let mut rng = Rng(0x9E3779B97F4A7C15);
    for attempt in 0..6 {
        println!("attempt {attempt}: {:.0} ms", backoff_ms(&mut rng, attempt, 500.0, 30_000.0));
    }
}
```

Without jitter, 1M clients that lost connection at the same instant retry at exactly 0.5 s, 1 s, 2 s...,
synchronized waves. With full jitter the same retries spread uniformly over the window, so the server sees a
flat arrival rate (the argument is in the AWS Architecture Blog post "Exponential Backoff and Jitter", 2015).

---

## 13. Diagnostic toolbox

| Question | Command (Linux; run inside a container on macOS) |
|---|---|
| Where does connection time go? | `curl -w 'dns=%{time_namelookup} connect=%{time_connect} tls=%{time_appconnect} ttfb=%{time_starttransfer} total=%{time_total}\n' -o /dev/null -s URL` |
| Socket states summary | `ss -s`; `ss -tan state time-wait \| wc -l` |
| Listen queues | `ss -ltn` (Recv-Q and Send-Q); `nstat -az TcpExtListenOverflows` |
| Per-connection TCP internals (cwnd, rtt, retrans) | `ss -ti dst HOST` |
| Retransmissions overall | `nstat -az TcpRetransSegs` or `netstat -s \| grep -i retrans` |
| Packet-level view of a handshake | `tcpdump -nn -i any 'tcp port 8080' -c 50`; flags `[S]`, `[S.]`, `[.]`, `[F.]`, `[R]` |
| DNS resolution and TTL | `dig example.com`; `dig +trace example.com`; `dig @1.1.1.1 example.com +norecurse` |
| Path and MTU | `traceroute`, `ping -M do -s 1472 HOST` |
| Port range and tuning | `sysctl net.ipv4.ip_local_port_range net.core.somaxconn net.ipv4.tcp_tw_reuse` |
| Conntrack pressure | `conntrack -C`, `sysctl net.netfilter.nf_conntrack_max` |
| Cache behaviour | `curl -sI URL` and read `Age`, `X-Cache`/`CF-Cache-Status`, `Cache-Control` |

Read tcpdump to see: SYN retransmits (dropped SYN or full backlog), RSTs after idle (keep-alive mismatch),
zero-window advertisements (slow reader), repeated ACKs (loss), and a 40 ms gap between two small writes
(Nagle + delayed ACK).

---

## 14. Day-by-day plan (7 days, 1.5-3 h/day)

Do the readings in this README in order; each day's practical work is in the other files of this module.
Lab and drill numbering is defined in those files; use the topic names below to find them.

| Day | Read | Do | Output |
|---|---|---|---|
| 1 | Sections 1-3.5 | `labs.md`: TCP inspection (handshake with `tcpdump`, `ss` states) and the connection-setup cost lab with `sdm proxy` latency injection. `drills.md`: RTT-counting and slow-start drills. | A table of measured TTFB for fresh vs reused connections at 0, 20, 50, 100 ms injected latency, compared with your RTT-count prediction. |
| 2 | Sections 3.6-3.8, 4, 5 | `labs.md`: ephemeral-port exhaustion experiment; Nagle/delayed-ACK experiment. `drills.md`: BDP and Mathis drills. | The measured port-exhaustion rate vs the `ports / 60 s` prediction; notes on what you changed to fix it. |
| 3 | Section 6 | `labs.md`: keep-alive on/off with `sdm load http`; idle-timeout mismatch experiment (backend closes early, observe errors). Start `project.md` milestone 1: HTTP/1.1 server. | Server passing the milestone-1 acceptance tests; graphs of latency with `--keepalive on/off`. |
| 4 | Section 7 | `labs.md`: DNS experiments with `dig` (TTL countdown, negative caching, `+trace`). `drills.md`: DNS TTL and failover drills. | A timeline of a simulated DNS cutover showing worst-case staleness. |
| 5 | Sections 8-9 | `labs.md`: CDN simulation with nginx caching in Docker (hit ratio, `proxy_cache_lock`, stale-if-error, key fragmentation). `project.md` milestone 2: connection pool and benchmark. | Hit-ratio curve under three cache-key policies; pool benchmark report. |
| 6 | Sections 10-11 | `labs.md`: WebSocket/SSE connection holding and reconnect storm (if provided in the labs); MTU and NAT exercises. `project.md` milestone 3: design doc on global content delivery for a news site. | Design doc draft with estimation (users, rps, bytes, hit ratio, origin load). |
| 7 | Sections 12-16 (examples, toolbox, anti-patterns, reading) | Finish `project.md`; do `drills.md` (redraw diagrams from memory) and `review.md` (self-check, one interview prompt, scored against the rubric). | Completed design doc; review score; list of items to revisit. |

If you have only 5 days: merge day 2 into 1 and day 6 into 5. If you have 9: split days 3 and 5 so each project
milestone has its own session.

---

## 15. Anti-patterns and interview traps

Anti-patterns:

1. **"We'll just open a connection per request."** Works at 10 rps and in a single AZ; fails at 500 rps or across
   regions.
2. **Tuning kernel parameters instead of reusing connections** (e.g., `tcp_tw_recycle` folklore).
3. **No timeouts**, or only a total timeout and no connect timeout; relying on defaults of 127 s / 15 min / forever.
4. **Equal idle timeouts at every layer.** Inner layers need strictly longer idle timeouts than outer ones.
5. **DNS round-robin as a load balancer or health-checked failover** with a long TTL and no max connection age.
6. **`Vary: Cookie` / `Vary: User-Agent`** on cacheable content; or purge-everything as a deployment step.
7. **Domain sharding and sprite hacks under HTTP/2**; or HTTP/2 for a single large download on lossy links.
8. **Un-jittered retry and reconnect loops**; retries at multiple layers.
9. **Trusting `X-Forwarded-For` from the client**; ignoring `Upgrade`/hop-by-hop headers in proxies.
10. **Assuming TCP "ACK" means the peer processed the message.** It means the peer's kernel has the bytes.

Interview traps:

* "A request takes 300 ms. Where does the time go?" Do not answer "the database". Decompose: DNS, TCP, TLS,
  server time, transfer; ask for RTT and whether the connection was reused.
* "Why is it slow from Asia but fine in the US?" RTT multiplication and slow start; propose edge termination
  and caching, **then** regional deployments and their consistency costs.
* "Make the site faster with HTTP/3." Quantify: it saves ~1 RTT of setup and avoids HOL under loss; it does nothing
  for slow servers or a 5 MB JavaScript bundle.
* "Use WebSockets for notifications?" Justify against SSE; discuss connection count, heartbeat, reconnect
  storms and where connection state lives.
* "DNS failover gives us HA." Calculate worst-case failover time (detection + TTL + client caching) and the
  connection pooling caveat.
* Giving numbers without stating assumptions; or claiming a CDN "solves" dynamic or personalized traffic.

---

## 16. Further reading

Books:

* *High Performance Browser Networking*, Ilya Grigorik (O'Reilly, 2013): TCP, TLS, HTTP/2, WebSockets, mobile
  networks; free online from the author. Slightly dated on HTTP/3, still the best single reference for this module.
* *TCP/IP Illustrated, Volume 1: The Protocols*, W. Richard Stevens (and Kevin Fall for the 2nd edition, 2011).
* *Computer Networking: A Top-Down Approach*, Kurose and Ross.
* *Designing Data-Intensive Applications*, Martin Kleppmann (2017): Chapter 8 on the trouble with networks and timeouts.
* *Site Reliability Engineering* (Google, 2016): chapters on load balancing in the datacenter and handling overload.
* *Systems Performance*, Brendan Gregg (2nd ed., 2020): the networking chapter, tools such as `ss` and `tcpdump`.
* *Unix Network Programming, Volume 1*, Stevens, Fenner and Rudoff: sockets, backlog, `SO_REUSEADDR`, `TCP_NODELAY`.

Specifications (the ones worth skimming): RFC 9293 (TCP, the consolidated 2022 spec), RFC 6928 (IW10),
RFC 5681 (congestion control), RFC 7323 (window scaling and timestamps), RFC 8446 (TLS 1.3), RFC 9000/9001/9002
(QUIC), RFC 9110-9114 (HTTP semantics, caching, HTTP/1.1, HTTP/2, HTTP/3), RFC 7541 (HPACK), RFC 1034/1035 and
RFC 2308 (DNS and negative caching), RFC 5861 (stale-while-revalidate / stale-if-error), RFC 6455 (WebSocket).

Papers and articles:

* Van Jacobson, "Congestion Avoidance and Control" (SIGCOMM 1988).
* Mathis, Semke, Mahdavi, Ott, "The Macroscopic Behavior of the TCP Congestion Avoidance Algorithm" (1997).
* Cardwell et al., "BBR: Congestion-Based Congestion Control" (ACM Queue, 2016).
* Langley et al., "The QUIC Transport Protocol: Design and Internet-Scale Deployment" (SIGCOMM 2017).
* Dan Kegel, "The C10K problem" (1999).
* Marc Brooker, "Exponential Backoff And Jitter" (AWS Architecture Blog, 2015).
* Jeff Dean and Luiz Barroso, "The Tail at Scale" (CACM, 2013): connects to the latency-amplification points here.
* Cloudflare's and Facebook's public post-mortems of the 2021 BGP/DNS outage (read the primary write-ups).

---
