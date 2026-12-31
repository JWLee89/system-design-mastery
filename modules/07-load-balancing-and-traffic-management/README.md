# Module 07: Load balancing and traffic management

A load balancer is the component that turns "a fleet of unreliable machines" into "one reliable endpoint", and
the same component is the place where most fleet-wide outages are amplified. It decides where every request
goes, which machines count as alive, how much each client may consume, what is dropped when demand exceeds
supply, and how fast new code receives traffic. Get those decisions right and a backend can die at peak without
a customer noticing. Get them subtly wrong and a 5% error blip becomes a 40-minute global outage because the
safety mechanism (retries, health checks, autoscaling) is what overloaded the survivors.

Companion files (written alongside this lesson): `labs.md` (9 labs on HAProxy, nginx and `sdm`), `project.md`
(build an L7 load balancer and prove it with failure injection), `drills.md` (estimation and reasoning drills),
`review.md` (self-check and interview prompts).

Language policy reminder: exercises are language-agnostic (HTTP, CLI, metrics). Code in this lesson is Rust
(edition 2024, std only), and every snippet was compiled before being pasted here.

## 1. Why it matters, and what goes wrong without it


The arithmetic that makes this a first-class discipline: with N identical backends each at utilisation rho, a
single failure moves rho to rho * N/(N-1). At N = 4 and rho = 0.8 the survivors run at 1.07: overloaded.
Capacity planning for load balancers is **N+1 at peak, not N+1 at average**, and the balancer must also remove
the dead backend quickly enough that the survivors do not collapse before it does.

Incidents this module teaches you to prevent:

* **The slow backend that drags the fleet.** One of eight backends is 5x slower (noisy neighbor, GC, bad disk).
  Round robin keeps sending it 12.5% of traffic. That traffic has 5x latency, so the fleet's p99 is that
  backend's p50, and with a bounded worker pool the slow one's queue grows without bound.
* **The retry storm.** A dependency has a 30-second blip. Three layers each retry 3 times. The dependency sees
  3^3 = 27x its normal load as it tries to recover, so the blip becomes a sustained outage (section 14).
* **The noisy tenant.** One customer's batch job consumes 70% of API capacity; the other 4,000 customers see
  errors. No per-tenant quota existed.

Staff-level skill here is not "put nginx in front". It is being able to answer, for any request path: what
happens when one backend is slow, when one is dead, when all are slow, when the balancer itself dies, when
clients retry, and when demand is 3x capacity. You will build that answer from numbers.

## 2. Mental model

A balancer is a **control loop around a set of queues**. Four decisions, in order, for every request:

1. **Admit?** (rate limit, quota, load shedding, auth). Cheap rejection protects everything downstream.
2. **Which pool?** (routing: host, path, header, weight, region, canary vs stable).
3. **Which member?** (algorithm: round robin, least connections, hashing, p2c) among members believed healthy.
4. **What if it fails?** (timeout, retry on another member, hedge, circuit-break, give up).

The "believed healthy" set is maintained by a second, slower loop (health checks and outlier detection), and
the pool size by a third, slower still (autoscaling). Every instability in this module is two of these loops
interacting with delay: retries (fast loop) saturating a pool while health checks (medium loop) eject members
and autoscaling (slow loop) has not noticed yet.

```mermaid
flowchart LR
    C[Clients] --> A{Admit?<br/>rate limit, shed}
    A -- reject 429/503 --> C
    A --> R[Route<br/>host/path/weight]
    R --> P1[Pool stable 95%]
    R --> P2[Pool canary 5%]
    P1 --> S{Select member<br/>algorithm}
    S --> B1[backend 1]
    S --> B2[backend 2]
    S --> B3[backend 3]
    B1 -. health / outlier .-> H[(healthy set)]
    B2 -. health / outlier .-> H
    B3 -. health / outlier .-> H
    H -. filters .-> S
    M[Autoscaler] -. resizes .-> P1
```

## 3. L4 versus L7

The layer determines what the balancer can see and therefore what it can decide.

**L4 (transport).** The balancer sees the TCP/UDP 5-tuple and nothing in the payload. It picks a backend per
*connection* (on SYN) and forwards every packet of that connection there. Two data-path styles:

* **Proxying (terminating) L4**: the balancer holds two TCP connections (client-side, backend-side) and copies
  bytes (HAProxy `mode tcp`, nginx `stream`). Costs a buffer copy; allows connection reuse tricks and source
  NAT.
* **Packet forwarding (non-terminating)**: the balancer rewrites or encapsulates packets without terminating
  TCP. With **NAT** the return path also traverses the balancer. With **DSR** (direct server return) the
  backend answers the client directly, spoofing the virtual IP, so the balancer only handles the small request
  direction (responses are typically 10-100x larger than requests, so DSR cuts balancer bandwidth by that
  factor, at the cost of needing backend network configuration and no response inspection). Linux IPVS and
  Facebook's Katran (XDP/eBPF) are of this family, and Google's Maglev (section 4) is a software
  packet-forwarder.
  A single modern core doing XDP forwarding is in the order of millions of packets per second
  (hardware-dependent); a user-space L7 proxy is in the order of tens of thousands of requests per second per
  core with TLS (approximate; measure).

**L7 (application).** The balancer terminates the client connection, parses the protocol (HTTP/1.1, HTTP/2,
gRPC), and makes a decision *per request*. It can route on path/host/header, retry elsewhere, rate limit per client, terminate TLS, and collect
per-request metrics that feed health decisions. It pays CPU for parsing and TLS and adds a hop (typically
0.1-1 ms in the same datacenter, approximate).

| Property | L4 | L7 |
|---|---|---|
| Unit of balancing | connection | request |
| Sees | IPs, ports, bytes | method, URL, headers, status, body |
| Cost per unit | very low | moderate (parse, TLS, buffers) |
| Retry on another backend | only before any byte is sent (connect failure) | yes, if request is idempotent or never reached a backend |
| Works with HTTP/2 and gRPC multiplexing | **poorly**: one long connection = one backend for hours | well: balances streams |
| Works with arbitrary TCP (Postgres, Redis, MQTT, SMTP) | yes | only if it understands the protocol |
| Preserves client IP | yes with DSR or PROXY protocol; NAT rewrites | needs `X-Forwarded-For` or PROXY protocol |
| Per-request observability | no | yes |
| Choose when | raw throughput, non-HTTP, front tier before L7 fleet | routing, canaries, rate limiting, retries, gRPC |

**The HTTP/2 trap (certain, and a classic interview question).** HTTP/1.1 clients usually open many
connections, so connection-level balancing approximates request-level balancing. gRPC and HTTP/2 multiplex
thousands of concurrent streams over one long-lived connection. An L4 balancer (including Kubernetes'
`ClusterIP` via kube-proxy, which balances connections) places that single connection on one backend and keeps
it there for hours. Symptom: 10 replicas, one at 90% CPU, nine nearly idle, worse after every deploy. Fix: L7 balancing
(Envoy, a gRPC-aware proxy), client-side balancing across a headless service, or periodic connection
recycling (`MAX_CONNECTION_AGE` on the server, which sends GOAWAY so clients reconnect).

## 4. Selection algorithms

Algorithms differ in *what state they need* and *whether it is shared across balancer instances*. The more
local the state, the cheaper, the more robust, and usually the less accurate.

### 4.1 The catalogue

**Round robin (RR).** Pick backends in a fixed cycle. O(1), no feedback. Equal request counts, not equal
load. It is optimal only when backends are identical and requests are equal-cost.

**Weighted round robin (WRR).** Backend i gets share w_i / sum(w). The naive form emits w_i consecutive
requests to each backend (a burst of 5 to one, then 1, then 1), which causes micro-bursts. **Smooth WRR**
(nginx's algorithm, section 17) interleaves: for weights 5:1:1 it produces `a a b a c a a` rather than
`aaaaabc`. Weights are static: they do not react to a slow backend.

**Random.** Uniform pick; stateless, so it works across any number of balancer instances. Imbalance is
balls-into-bins (4.2).

**Least connections (LC) / least outstanding requests.** Pick the backend with the fewest in-flight
connections (or requests, for L7: AWS calls this "least outstanding requests" on ALB). Feedback-driven: a slow
backend accumulates in-flight work and receives less. With *k* balancer instances each sees only its own
share of the in-flight work. Weighted variant: minimize in_flight / weight. Pitfall: a brand-new empty backend wins every
comparison and is stampeded (section 6, slow start).

**Least response time / peak EWMA.** Pick the backend with the lowest latency estimate times (in_flight + 1).
NGINX Plus has `least_time`; Finagle and Linkerd use *peak EWMA* (latency EWMA that jumps up at once on a slow
sample and decays slowly) combined with p2c. Catches slowness that is not queueing. Risk: a
backend that returns *fast errors* looks like the best backend and attracts all traffic ("black-holing").
Mitigation: count errors as slow samples (penalize failures with a large latency).

**Power of two choices (p2c).** Pick two backends uniformly at random, send to the one with less load
(in-flight, or in-flight x EWMA latency). Detail in 4.2. Used by Envoy (`LEAST_REQUEST`, `choice_count` 2 by
default), HAProxy (`balance random(2)`), nginx (`random two least_conn`), Linkerd and Finagle.

**IP hash / source hash.** hash(client IP) mod n. Gives crude affinity with no state. Breaks when n changes
(about (n-1)/n of clients move on mod-n rehash), and many clients behind one NAT or proxy share one hash
(nginx's `ip_hash` uses the first three octets of an IPv4 address, so a /24 maps to one backend). Resist as
a session mechanism; see section 7.

**Consistent hashing.** Map backends (with V virtual nodes each) onto a ring; a key goes to the next point
clockwise. Adding or removing one of n backends remaps only about 1/n of the keys instead of (n-1)/n (Karger
et al., 1997). Load imbalance from random placement: the relative standard deviation of per-backend load is
about 1/sqrt(V), so V = 100 gives about 10% (approximate); V = 1000 gives about 3%. Alternatives: rendezvous
(highest-random-weight) hashing, O(n) per lookup but trivial to implement and unbiased; jump consistent hash
(Lamping and Veach, 2014), O(ln n), zero memory, but backends must be numbered 0..n-1 and only the last can be
removed. HAProxy `hash-type consistent`, nginx `hash $key consistent` (ketama-compatible), Envoy `RING_HASH`.
`sdm sim shard --scheme consistent|rendezvous|jump` measures all three.

**Bounded-load consistent hashing.** Plain hashing sends a hot key's entire traffic to one node. "Consistent
Hashing with Bounded Loads" (Mirrokni, Thorup, Zadimoghaddam; arXiv 2016, SODA 2018) caps every node at
ceil((1 + eps) x average load) and, when the target node is full, walks to the next node on the ring. Keeps
locality for most keys, bounds the worst case. Implemented in HAProxy (`hash-balance-factor`) and Envoy ring
hash variants.

**Maglev hashing (the idea).** From "Maglev: A Fast and Reliable Software Network Load Balancer" (Eisenbud et
al., NSDI 2016). Each backend generates a pseudo-random *permutation* of the slots of a lookup table of prime
size M (offset and skip derived from hashes of its name). Backends take turns claiming their most preferred
still-free slot until the table is full. A connection's hash indexes the table. Properties: every backend
gets within one slot of M/n (near-perfect evenness, unlike a ring), lookup is one array index, and when a
backend is removed only a small extra fraction of slots owned by survivors change. In the Rust example in
section 17 with M = 65,537 and 5 backends, removing one remapped 0.10% of survivors' slots, on top of the 20%
that necessarily move. Maglev instances also keep a per-connection table so that in-flight connections survive
table changes, and use ECMP to spread packets across Maglev machines, which therefore need no shared state.

### 4.2 Why p2c works, and what it costs

Balls into bins: throw n balls into n bins uniformly and the max load is Theta(ln n / ln ln n). Throw each ball
at the less loaded of **two** random bins and the max load drops to ln ln n / ln 2 + O(1): an *exponential*
improvement (Azar, Broder, Karlin, Upfal, "Balanced Allocations", 1994/1999). Third and fourth choices improve
only the constant. I simulated this while writing the lesson (n = 10,000, approximate single runs): with one
choice the fullest bin held 6 balls, with two choices 3, with three choices 3. The theory predicts the gap
widens slowly with n, but at practical sizes the win is "max load roughly halves", and **you never touch more
than two backends' state**.

Why that matters operationally:

* **O(1) and local.** Join-shortest-queue needs the load of all n backends; p2c reads two numbers.
* **Resists herding.** With stale information, "pick the global minimum" makes every balancer instance pick
  the *same* backend within one staleness interval, which then spikes (Mitzenmacher, "How Useful Is Old
  Information?", 2000). p2c's randomness spreads the herd across candidate pairs. A least-connections
  balancer in a fleet of 20 instances is a herd generator; p2c is not.

Costs: imbalance is not zero (the max is small, not 1), it cannot encode affinity, and it adds a little
variance versus an ideal global JSQ. Design choice: if your information is in-flight counts local to the
balancer, you are done; if you also have per-backend latency EWMAs, use `in_flight * ewma_latency` as the
load score (peak EWMA).

### 4.3 The queueing-theory view: why "load-aware" beats "equal"

Model each backend as a server with service rate mu. With **random or round-robin** routing, each backend
sees an independent stream: n parallel M/M/1 queues. With **join-shortest-queue** (or a central queue), the
n backends behave much like one M/M/n queue. With mu = 1 and utilisation rho = 0.9, mean sojourn time
(wait + service, in service-time units) is:

| Routing | Model | Mean sojourn at rho = 0.9 |
|---|---|---|
| Random (one backend) | M/M/1 | 10.0 service times |
| Pooled, 4 servers | M/M/4 | 2.97 |
| Pooled, 8 servers | M/M/8 | 1.88 |
| Pooled, 16 servers | M/M/16 | 1.37 |

(Computed from the Erlang C formula; reproduce with `sdm sim queue --servers C`.) Round robin is better than
random (arrivals to each backend are smoother than Poisson), but still sits much closer to the first row than
the last at high load. This is the entire quantitative case for load-aware balancing: **at high utilisation
the pooled system is several times faster at the same hardware**. At low utilisation (rho < 0.5), all
algorithms look the same, which is why they all look fine in demos.

The **heterogeneity counter-example** is starker. Four backends, each `max_concurrent` = 8. Three have
service time 20 ms (capacity 8/0.020 = 400 rps each); one has 100 ms (capacity 80 rps). Total real capacity:
1,280 rps.

* Round robin gives each backend lambda/4. The slow one saturates at lambda/4 = 80, so lambda = **320 rps**.
  Above that its queue fills, it returns 503s or times out, and 25% of traffic fails while 3 backends idle
  at 20% utilisation. The fleet's usable capacity is n x min(capacity_i).
* Least connections (or p2c) lets the slow backend's in-flight count rise, so it receives a smaller
  share, close to 80/1,280 = 6%. Usable capacity approaches 1,280 rps.

Rule: **round robin's capacity is n times the weakest backend's**; load-aware algorithms reach the sum.

### 4.4 Algorithm selection table

| Algorithm | State | Adapts to slow backend | Affinity | Herding risk (multi-LB) | Choose when | Avoid when |
|---|---|---|---|---|---|---|
| Round robin | counter | no | no | none | homogeneous backends, uniform cheap requests | variable request cost, heterogeneous nodes |
| Smooth WRR | counters + weights | no (static) | no | none | known heterogeneous capacity (mixed instance types) | capacity changes dynamically |
| Random | none | no | no | none | many LB instances, uniform workload | small pools (variance) |
| Least connections | in-flight per backend | yes | no | **high** with many LB instances or stale counts | single LB, variable request cost, long requests | many instances, bursty arrivals, new empty nodes without slow start |
| Peak EWMA x in-flight | in-flight + EWMA | yes, incl. non-queueing slowness | no | low (with p2c) | latency-sensitive RPC meshes | failures return fast (must penalize errors) |
| p2c on in-flight | in-flight | yes | no | **low** | the default for L7 fleets | needs affinity |
| IP hash | none | no | weak | none | crude affinity, no better option | NAT-heavy clients, changing pool sizes |
| Consistent hash | ring | no (unless bounded-load) | yes | none | cache locality, sticky sharding | hot keys without a bound |
| Maglev | lookup table | no | yes | none | L4, huge connection counts, minimal disruption | small simple setups |

Default recommendation: **p2c on in-flight requests** for stateless services, **bounded-load consistent
hashing** when locality (cache or shard ownership) is the goal. Know both well enough to defend them.


## 5. Where the state lives

Load-aware algorithms need state, and where it lives decides correctness. **Local counts** (this instance's
in-flight requests) are blind to other instances but, with k instances each carrying 1/k of the load, they are an
unbiased sample of the truth, which is exactly what p2c needs. **Backend-reported load** (gRPC ORCA reports,
response headers) sees everyone's traffic but is stale by an RTT plus a polling interval. **Central
coordination** (a shared Redis of counts) is a SPOF and a hop worse than the problem it solves; it is justified
for rate limiting (section 10), where the count is the product, almost never for selection.

## 6. Health checking, outlier detection, slow start, draining

The balancer's set of "healthy" members is a belief about the world. Errors in the belief fall into two
types, and both hurt: **false negatives** (dead backend still receives traffic: errors) and **false
positives** (healthy backend ejected: capacity loss, possible cascade).

### 6.1 Active versus passive

* **Active**: the balancer sends probes (TCP connect, or HTTP `GET /health`, expecting 2xx/3xx) every
  `inter` ms. HAProxy: `option httpchk GET /health`, `inter 2s fall 3 rise 2`. Detects failures on idle
  backends and detects *recovery*. Costs probes (n balancers x m backends x 1/inter) and only tests what the
  probe exercises.
* **Passive**: observe real traffic. nginx open source: `max_fails=3 fail_timeout=30s` marks a server
  unavailable for 30 s after 3 failures within 30 s (note it only reacts to what `proxy_next_upstream`
  counts as a failure; by default errors and timeouts, not HTTP 500s). HAProxy: `observe layer7`
  `error-limit 10 on-error mark-down`. Envoy **outlier detection**: eject on `consecutive_5xx` (default 5) or
  success-rate outliers, for `base_ejection_time` (default 30 s) multiplied by the number of times ejected,
  never ejecting more than `max_ejection_percent` (default 10%) of the pool. Detects failure at traffic
  speed and sees *real* errors, but cannot see recovery of a backend it no longer sends traffic to (hence
  timed re-admission).
* **Both** is the standard: passive for fast ejection, active for recovery and idle detection.

### 6.2 The detection arithmetic

With probe interval I, failure threshold `fall` = F and probe timeout T, the worst-case time from failure to
ejection is about F x I (+T). Mean is about (F - 0.5) x I (+T), because the failure lands uniformly inside
an interval. Recovery takes `rise` x I.

Error window for a backend crash, no retries: lambda requests/s, n backends, round robin share lambda/n.

    failed requests = (lambda / n) x detection_time

Example: lambda = 2,000 rps, n = 4, I = 2 s, F = 3: worst case 6 s x 500 rps = 3,000 failed requests (2.5% of
that minute's 120,000). Shortening to I = 500 ms, F = 2 gives 1 s, 500 failures, but raises false positives (a
1.2 s GC pause now trips the check). With **retry-on-connect-failure** or passive checks, the window shrinks
to roughly one request's latency, because the *first* failed request ejects the backend for the following
ones. This is why production systems use both mechanisms.

### 6.3 Flapping and panic

**Flapping**: a backend oscillating between up and down because it is *overloaded*, not broken. Ejected, it
sheds load and recovers; re-admitted, it receives a full share, falls over. Visible as a sawtooth in healthy
count with period roughly F x I + R x I + overload time. Fixes: slow start, hysteresis (`rise` > `fall`),
exponentially increasing ejection times (Envoy), and capacity.

**Deep health checks cascade.** If `/health` checks the database and the database is slow, *every* backend
fails its check at once and the balancer ejects the entire fleet, turning a degraded dependency into a total
outage. Separate **liveness** (process is alive; used to restart), **readiness** (can serve now; used by the
balancer), and **dependency health** (reported as a metric, not as an ejection signal). Do not eject on a
shared dependency's state.

**Panic mode.** If the healthy fraction falls below a threshold, a balancer should stop trusting its own
health data. Envoy's `healthy_panic_threshold` (default 50%) makes it route to *all* hosts, healthy or not,
when fewer than half are healthy, on the reasoning that sending traffic to everything is better than
overloading a tiny remnant with 100% of the load. The principle to be able to defend: **the balancer must never let ejections reduce
capacity below demand**; sometimes serving 30% errors beats serving 100% errors.

### 6.4 Slow start

A newly added or recovered backend is cold: empty caches, unwarmed JIT, empty connection pools, lazily
loaded data. Hitting it with full load immediately yields slow responses; and with least-connections it
receives *more* than a fair share because its in-flight count is zero. **Slow start** ramps the backend's
effective weight from near 0 to 100% over a window: HAProxy `slowstart 30s`, nginx Plus `slow_start=30s`,
AWS ALB "slow start duration" (30-900 s), Envoy `slow_start_config`. Linear ramp weight(t) = w x t/S.

### 6.5 Connection draining

Removing a backend without dropping requests is a four-step protocol:

1. **Stop new**: mark the backend draining (weight 0 or "drain" state: HAProxy `set server be/s1 state drain`
   on the runtime API; AWS target deregistration delay, default 300 s; nginx `nginx -s reload` lets old
   workers finish existing requests and `worker_shutdown_timeout` bounds it).
2. **Finish in-flight**: wait until in-flight reaches 0 or a deadline.
3. **Handle keep-alive**: idle persistent connections would otherwise receive the next request that races the
   close. Send `Connection: close` on the last response (HTTP/1.1) or GOAWAY (HTTP/2), so clients reconnect
   (to someone else).
4. **Terminate** the process.

The **Kubernetes race** to know cold: when a pod is deleted, endpoint removal (propagated to proxies and
load balancers) and SIGTERM to the container happen *concurrently*, not sequentially. A process that exits
immediately on SIGTERM keeps receiving traffic from balancers that have not yet seen the endpoint removal
(typically a few seconds), producing connection resets on every deploy. Standard mitigation: a `preStop`
sleep (about 5-15 s) so the pod keeps serving while removal propagates, then graceful shutdown within
`terminationGracePeriodSeconds` (default 30 s). Draining long-lived connections (WebSockets, streaming) needs
its own bound, section 15.

```mermaid
stateDiagram-v2
    [*] --> Warming: added
    Warming --> Healthy: rise consecutive passes (+ slow start ramp)
    Healthy --> Suspect: 1 failure
    Suspect --> Healthy: pass
    Suspect --> Down: fall consecutive failures / outlier eject
    Down --> Warming: rise consecutive passes
    Healthy --> Draining: operator / deploy
    Draining --> [*]: in-flight == 0 or deadline
```

## 7. Session affinity, and designing services that do not need it

**Affinity (stickiness)**: requests from the same client go to the same backend. Mechanisms: source-IP hash;
a balancer-set cookie (HAProxy `cookie SRV insert indirect`; the cookie names the backend); an application
session id hashed or looked up in a stick table (HAProxy `stick-table`).

Why people reach for affinity: in-process session state, local caches, WebSockets, upload resumption. Its costs:

| Cost | Mechanism |
|---|---|
| **Uneven load** | one heavy user pins one backend; load balances by *user count*, not work |
| **Lost sessions on failure** | the backend dies and takes its sessions with it (users logged out, carts lost) |
| **Autoscaling is blunted** | new backends only receive *new* sessions; existing sessions stay on hot nodes, so scale-out does not relieve the hot nodes for hours |
**Make services stateless where you can**: session in a signed token (JWT-style, with revocation cost), or in
an external store (Redis; one extra hop of about 0.3-1 ms, and now Redis availability is on your request
path), caches keyed so any node can fill them, uploads to object storage. Then any backend can serve any
request, balancing can be load-aware, failure is invisible.

**Where affinity is legitimately right**: (1) *locality for performance*, such as cache or shard ownership,
where a miss is slow but not wrong, so use **soft affinity**, bounded-load consistent hashing that falls back
when the owner is overloaded or dead; (2) *long-lived connections* (WebSocket) which are inherently pinned
after the handshake; (3) *stateful engines* (a game room, a document-editing session) where one node owns
the state, and the right design is explicit **ownership routing** (a directory or consistent hash of the
room id) with state recoverable elsewhere. Rule: affinity should be an optimization with a safe fallback,
never a correctness requirement. If losing the sticky backend loses data, you have a stateful service and need
replication, not stickiness.

## 8. Topologies and balancer high availability

| Topology | Where the choice is made | Strengths | Weaknesses | Examples |
|---|---|---|---|---|
| **DNS** (multiple A/AAAA records, weighted or latency-based) | client resolver | no data-path hop; trivially global | TTL caching (clients and resolvers ignore or extend TTLs), no connection awareness, coarse health, failover in minutes | Route 53 weighted/latency/failover routing |
| **Dedicated L4/L7 tier** | proxy fleet | full control, central policy | extra hop, a fleet to run, must itself be HA | HAProxy, nginx, Envoy, cloud ALB/NLB |
| **Sidecar** | proxy next to each client service | per-service policy, mTLS, retries, locality; no central bottleneck | N proxies to upgrade, per-pod CPU/memory (tens of MB, approximate), config distribution | Envoy in a service mesh |
| **Client-side** (library) | in the caller | no extra hop, p2c with local state, fastest failure reaction | a library per language, upgrade drag, needs service discovery | gRPC client LB, Finagle, Ribbon-style |
| **Anycast** | the network (BGP picks the nearest announcing site) | nearest-site routing, DDoS dilution, fast site withdrawal | a path change can re-route an established TCP flow to another site; coarse control | CDN edges, public DNS |
| **GSLB** | DNS plus health plus geography/latency policy | multi-region failover and steering | DNS TTL bounds failover time; stale caches | Route 53, Cloudflare-style load balancing |

### 8.1 The balancer as a single point of failure

You added a balancer to remove a SPOF; you must not become one. Options:

* **Active-passive with a floating IP (VRRP, RFC 5798, implemented by keepalived).** Two balancers share a
  virtual IP. The master (highest priority) multicasts advertisements (default every 1 s, to 224.0.0.18,
  IP protocol 112). If the backup misses them for Master_Down_Interval = 3 x advert_interval + skew time
  (skew = (256 - priority)/256 s), about 3 s with defaults, it claims the VIP and sends gratuitous ARP so
  switches relearn the MAC. Failover is a few seconds; in-flight TCP connections are lost unless connection
  state is replicated (conntrackd/IPVS sync). **Split brain**: a network partition between the two makes both
  claim the VIP; duplicate-IP chaos follows. Mitigations: a dedicated heartbeat network, tracking scripts that
  demote on local failure, and fencing. Cloud networks often do not allow gratuitous ARP, which is why clouds
  use API-driven IP reassignment or managed balancers.
* **Active-active behind ECMP.** Routers hash flows across several balancers announcing the same VIP via BGP.
  Capacity scales horizontally, but a balancer death **remaps** some existing flows onto balancers that do not
  know them. Maglev's consistent hashing (same backend choice whichever instance receives the packet) and
  GitHub's GLB director (rendezvous hashing with a secondary choice) solve exactly this.

## 9. API gateways

An API gateway is an L7 balancer plus *cross-cutting policy*: authentication (token validation), per-client
rate limits and quotas, request/response transformation, version routing, request size limits, CORS, caching,
metrics, and usage billing. Examples: Kong, Envoy-based gateways, AWS API Gateway, nginx with modules.

| Concern | Gateway | Service |
|---|---|---|
| Authn (is the token valid) | yes (offload) | trusts the gateway or re-verifies |
| Authz (may this user do this) | coarse (scope, plan) | fine-grained (resource-level), always |
| Rate limit / quota | yes (per key, per plan) | defensive limits on expensive operations |
| Business logic | **no** | yes |
| Aggregation (fan out, compose) | sometimes (BFF pattern) | prefer a dedicated BFF service |

## 10. Rate limiting

Rate limiting protects **capacity** (total throughput), **fairness** (one tenant cannot starve others),
**cost** (paid downstream calls), and **security** (credential stuffing). It is different from load shedding
(section 11): rate limits enforce *policy per client regardless of system health*; shedding reacts to *system
state regardless of client identity*. Production systems need both.

### 10.1 The algorithms

**Token bucket.** A bucket of capacity B (burst) refills at r tokens/s; a request takes `cost` tokens or is
rejected. Invariant: in any interval of length T, at most B + r x T cost is admitted. Allows bursts up to B
then enforces the average r. Implementation is O(1) state per key (tokens, last-refill timestamp) with *lazy
refill* on each request (Rust example, section 17); no timer needed. Stripe, AWS API Gateway, and most
public APIs use this. **Retry-After** is computable exactly: (cost - tokens) / r.

**Leaky bucket.** Two flavors that are often conflated. As a **meter** (the "leaky bucket as a meter" of
ATM, GCRA) it admits at most r with burst tolerance B: mathematically equivalent to a token bucket. As a
**queue** it buffers requests and drains them at a constant rate r, which *shapes* traffic (smooth output)
but adds queueing delay; the queue's capacity is the burst. nginx `limit_req` is a leaky bucket queue:
`rate=10r/s burst=20` queues up to 20 excess requests and releases them at 10/s; with `nodelay` it admits
burst requests immediately but still *accounts* them against the bucket (so subsequent requests are refused
until the bucket drains). Use the queue form when the downstream needs smoothness; the meter form when you
want low latency and explicit rejection.

**Sliding window log.** Store every request timestamp and count those in (now - W, now]: exact, but memory is
O(limit) per key (1 million users x 1,000-request limits is up to 10^9 timestamps), so reserve it for small,
high-value limits such as login attempts.

**Fixed window counter.** Count per key per window (for example per minute: `INCR key:minute_17`). O(1),
trivially distributed. Flaw: **boundary burst**: 100 requests at 12:00:59 and another 100 at 12:01:00 are
both "within limit" yet 200 arrive in 2 seconds, 2x the intended rate.

**Sliding window counter.** Keep the current and previous fixed-window counts; estimate the sliding count
as prev x (1 - elapsed_fraction) + cur. O(1) memory, smooth boundary (Rust example). It assumes the
previous window's requests were uniformly distributed, so it is approximate: Cloudflare reported that this
approximation wrongly allowed or limited about 0.003% of 400 million requests in their analysis (their blog
on scaling rate limiting; quoted as approximate). Often the best default for "N per minute" limits.

**Fairness.** The goal is **max-min fairness**: no tenant exceeds its share while others are unsatisfied, yet
idle capacity is usable by anyone. A static 1/n quota wastes idle capacity; **hierarchical buckets** give each
tenant a guaranteed rate plus a shared burst pool. The sum of guaranteed quotas must fit under real capacity
(overbooking is a deliberate choice with a failure plan). Amazon's Builders' Library "Fairness in multi-tenant
systems" covers quotas plus shuffle sharding.

**Concurrency limit** (not a rate): cap in-flight requests per key or per service. Directly bounds resource
use and is self-adjusting under slowness (slower responses mean fewer admitted per second, which is exactly
the protection you want). Netflix's `concurrency-limits` library adapts the limit using AIMD or a Vegas-style
latency gradient. Stripe's engineering writeup on rate limiters ("Scaling your API with rate limiters", 2017)
describes four layered limiters: request rate, concurrent requests, a fleet-usage load shedder and a
worker-utilization load shedder.

| Algorithm | Memory/key | Burst behavior | Accuracy | Smooth output | Choose when |
|---|---|---|---|---|---|
| Token bucket | O(1) | allows B | exact | no | the default API limiter |
| Leaky bucket (queue) | O(queue) | absorbs B by delaying | exact | **yes** | protect a fragile downstream |
| Fixed window | O(1) | up to 2x at boundary | exact per window | no | coarse quotas (per day), cost-critical simplicity |
| Sliding log | O(limit) | none | exact | no | small high-stakes limits |
| Sliding window counter | O(1) | smoothed | approximate | no | "N per minute" at scale |
| Concurrency limit | O(1) | n/a | exact | n/a | protect CPU/worker pools |

### 10.2 Distributed rate limiting

A limiter in each gateway instance with limit L/k per instance (k instances) is simple and has no shared
state, but wrong when traffic is uneven across instances (one instance's client hits L/k while others sit
idle: false rejects) and when k changes. A **shared counter in Redis** is exact:

* The race: `GET` then `INCR` is not atomic. `INCR` then `EXPIRE` is also not (a crash between them leaves
  a key with no TTL, a permanent lockout). Use a **Lua script** (`EVAL`/`EVALSHA`): Redis runs a script
  atomically with respect to other commands, so read-modify-write of (tokens, timestamp) is safe. One script
  call is one round trip.
* Cost: an RTT per request (about 0.2-1 ms in-datacenter, approximate), and Redis becomes a dependency of the
  request path: a Redis single-instance sustains on the order of 100,000 simple ops/s (hardware-dependent),
  so shard keys across Redis nodes with the client key as the shard key, or limit centrally only the
  expensive endpoints.
* **Failure policy is a product decision**: *fail open* (limiter down means admit; protects availability,
  exposes you to overload and abuse) or *fail closed* (reject; protects the backend, causes an outage). Most
  APIs fail open with a local fallback limiter at, say, 2x the nominal per-instance share.

### 10.3 Keys and tiers

The **key** defines who is limited: API key, user id, tenant id, IP, IP+route, or a composite. IP is the
weakest (NAT shares an IP among thousands; attackers rotate). Layer them: per-IP at the edge for abuse,
per-API-key for contracts, per-tenant for fairness, per-endpoint for cost (a search call may cost 20 tokens, a
GET one: **weighted cost** per request).

### 10.4 Telling the client: 429, Retry-After, headers

* **429 Too Many Requests** (RFC 6585) for rate limiting; **503 Service Unavailable** for overload shedding.
  Distinguishing them tells clients whether it is "you" or "everyone". Do not use 403 or 500.
* **`Retry-After`** (RFC 9110): seconds or an HTTP date. Compute it, do not guess. Well-behaved clients wait
  at least that long. Add **jitter** to client waits; clients that all got "Retry-After: 1" and all retry at
  exactly T+1 s recreate the spike.
* Informational headers are not standardized. GitHub and many others use `X-RateLimit-Limit`,
  `X-RateLimit-Remaining`, `X-RateLimit-Reset`; the IETF HTTPAPI working group has an Internet-Draft
  for `RateLimit` / `RateLimit-Policy` headers (status: draft, verify current state before relying on
  names). Document your own semantics precisely (is Reset epoch seconds or seconds-remaining?).
* Make limits **observable**: counters of allowed/limited per key class, and logs sampling limited keys.
  Roll out new limits in **shadow mode** (count, log, do not reject) for a week first; a limit set from
  guesses will block legitimate peaks.

## 11. Load shedding, admission control, backpressure

**Overload math.** An M/M/1 server's mean sojourn time is 1/(mu - lambda); in service-time units, 1/(1 - rho).

| Utilisation | Mean sojourn / service time |
|---|---|
| 0.5 | 2x |
| 0.8 | 5x |
| 0.9 | 10x |
| 0.95 | 20x |
| 0.99 | 100x |

Beyond rho = 1 with an unbounded queue, wait grows without limit: **latency is unbounded and the throughput
that still counts (responses delivered before the client's deadline) goes to zero**. The server is busy but
doing no useful work. This is *congestion collapse*, and the only defence is to refuse work.

**Load shedding**: when the system is overloaded, deliberately reject a fraction of requests early and cheaply
so the rest succeed. Rules (see Amazon's "Using load shedding to avoid overload" and Google SRE "Handling
Overload"):

1. **Shed early**, before parsing, auth, or queueing; rejection must cost orders of magnitude less than service.
2. **Bound every queue** (by length *and* by age). Drop work whose deadline has already passed: serving it
   is pure waste. Propagate deadlines in requests (gRPC deadlines, an `X-Request-Deadline` header) and
   check them before starting work.
3. **Prioritize**: shed low-priority traffic (batch, prefetch, health of non-critical features) first;
   protect login, checkout, and the health endpoints. Google's criticality levels (`CRITICAL_PLUS`,
   `CRITICAL`, `SHEDDABLE_PLUS`, `SHEDDABLE`) are the textbook example.
4. **LIFO under overload**: with a FIFO queue, in overload every served request is one that waited longest,
   and so is the most likely already abandoned. **Adaptive LIFO** (serve newest first once queueing
   delay exceeds a threshold) with CoDel-style controlled delay maximizes the number of requests answered
   within deadline (Facebook, "Fail at Scale", ACM Queue 2015; CoDel: Nichols and Jacobson, ACM Queue 2012).

**Admission control** is the decision point: static (max concurrent requests, a configuration from load
tests: concurrency limit = capacity (rps) x acceptable latency, by Little's law), or *adaptive*, where the
limit is adjusted on observed latency (AIMD: add 1 per good window, multiply by 0.9 on latency above target).
Google SRE also documents **client-side adaptive throttling**: each client tracks `requests` and `accepts`
over a recent window (two minutes) and rejects locally with probability max(0, (requests - K x accepts) /
(requests + 1)) with K = 2 (the book's example). When the backend starts rejecting, clients stop sending before
the request leaves the client, reducing even the rejection cost.

**Backpressure** propagates "slow down" upstream instead of buffering. Mechanisms: TCP flow control (receive
window), HTTP/2 flow control, bounded queues that block or reject producers, 503/429 status codes, reactive
streams demand signals. A system without backpressure converts overload into memory growth and eventually an
OOM kill (which is the worst possible shedding policy: random and total). Rule: every buffer in the system
needs a defined behavior when full (block, drop-oldest, drop-newest, reject) chosen deliberately.

## 12. Autoscaling

Autoscaling changes the pool size. It is the slowest of the control loops and the most commonly mis-tuned.

**Reactive** scaling observes a metric and adjusts. Kubernetes HPA computes
`desired = ceil(current x currentMetric / targetMetric)`, evaluates every 15 s by default, ignores changes
within a 10% tolerance, and uses a scale-down stabilization window (default 300 s) that takes the highest
recommendation over the window to avoid thrash. AWS target tracking is the same idea. **Predictive** scaling
forecasts from history (daily and weekly seasonality) and scales ahead of the ramp; AWS offers predictive
scaling; you can also schedule known events (a marketing push at 12:00). Predictive wins when the lead time
(instance boot plus warm-up) is longer than the ramp, loses on unprecedented spikes. Use **both**: predictive
for baseline, reactive for surprise.

**Scale on the right signal.**

| Signal | Good for | Problem |
|---|---|---|
| CPU % | CPU-bound stateless services | useless for I/O-bound services (CPU 20% while queues overflow); lags |
| In-flight / concurrency per replica | request/response services | needs instrumentation; near-ideal (it is the utilisation, by Little's law) |
| Latency (p95) | direct SLO link | latency is a *lagging* signal that rises sharply only near saturation; also rises when a dependency is slow, where adding replicas does nothing |
Sizing from first principles: required replicas = ceil(lambda x S / (c x rho_target)) where S is mean service
time, c is concurrency per replica, and rho_target is typically 0.5-0.7 to leave headroom for N-1, bursts and
slow scale-out. Example: lambda = 3,000 rps, S = 40 ms, c = 8 (worker threads), rho_target = 0.6: 3,000 x
0.040 = 120 busy-worker-equivalents; 120 / (8 x 0.6) = 25 replicas.

**The delay budget.** Total reaction time = metric aggregation (15-60 s) + decision interval (15-60 s)
+ provisioning (VM: 60-180 s; container on existing node: 5-30 s; with image pull: more) + warm-up (30 s+).
That is **1-5 minutes** for a typical cluster, approximate. A spike that doubles traffic in 30 s will hit the
existing fleet for several minutes. So you need headroom (target 50-60% utilisation), shedding to survive the
gap, and possibly over-provisioning for known events.

**Thrash (flapping at the fleet level).** Scale-out reduces load per replica below the scale-in threshold, the
fleet shrinks, load per replica rises, scale-out fires: a sawtooth that wastes money and sheds connections
each cycle. Remedies: cooldowns (asymmetric: scale out fast, scale in slow, with a 5-15 minute scale-in
stabilization), a hysteresis gap between thresholds (scale out above 70%, in below 40%), step limits (add at
most 100% or 4 pods per interval, remove at most 10%), and not scaling in on a metric your own scale-out just
changed.

## 13. Traffic shifting: blue/green, canary, weighted routing

**Canary.** Send a small weighted fraction (1%, then 5%, 25%, 50%, 100%) to the new version and compare
its metrics against the baseline (error rate, latency, saturation, business metrics) before promoting.
Automated by Argo Rollouts and Flagger on Kubernetes. Pros: limits blast radius to the canary fraction,
detects bugs that only appear on production traffic. Cons: takes longer, needs good metrics, two versions
coexist (compatibility again), and sticky sessions complicate it.

**How long must a canary run?** Statistics decide, not hope. To detect an error-rate regression from 0.1% to
0.2% at 5% significance and 80% power you need about 23,000 requests in the canary group (two-proportion
test: n = (1.96 + 0.84)^2 x (p1 q1 + p2 q2) / (p2 - p1)^2, approximate). At 1,000 rps total and a 1% canary
(10 rps) that is about 39 minutes. A 5% canary (50 rps) needs about 8 minutes. Lesson: **the canary fraction
and duration are linked by the effect you need to detect**; tiny canaries on low traffic detect only
catastrophic failures. Also compare canary against a *simultaneous baseline* (same time, same traffic mix),
not against last week.

**Weighted routing details.** Weights are *probabilities per request*, so at 1% the first 100 requests may
contain 0 or 3 canary hits; short windows are noisy. For consistent user experience, hash a stable user key
into the 0-99 range and send users below the canary percentage to the canary (so no user flips between
versions, and the cohort grows monotonically as the percentage rises). Header-based routing (internal staff
first), shadow (mirror) traffic (copy requests to the new version and discard responses, for load and
correctness tests with no user impact; beware side effects: the shadow must not write to real stores or
send emails), and ring deployments (employees, then one region, then the world) are variants.

```mermaid
flowchart LR
    LB[L7 balancer<br/>weights] -- 95% --> V1[v1 pool x20]
    LB -- 5% --> V2[v2 canary x2]
    V1 --> M[(metrics)]
    V2 --> M
    M --> G{gate:<br/>err, p99, saturation<br/>canary <= baseline x 1.1}
    G -- pass --> P[raise weight]
    G -- fail --> RB[weight 0 + alert]
```

## 14. Retries, timeouts, hedging

### 14.1 Retry amplification

Retries convert a transient failure into extra load at precisely the moment capacity is short. If a request
may be attempted up to a times at each of d layers in a call chain, the bottom service sees up to a^d times
the original load on failure: (a = 3, d = 3) gives **27x**. Worse, load rises *because* the dependency is
failing, which keeps it failing. This is a **metastable failure**: a trigger (a 30 s blip) starts a state
(retry-saturated) that persists after the trigger is gone, sustained by the very mechanism meant to help.

```mermaid
sequenceDiagram
    participant C as Client (3 tries)
    participant G as Gateway (3 tries)
    participant S as Service (3 tries)
    participant D as DB (fails)
    C->>G: req
    G->>S: attempt 1
    S->>D: attempt 1,2,3 (all fail)
    S-->>G: 500
    G->>S: attempt 2 (3 more DB calls)
    G->>S: attempt 3 (3 more DB calls)
    G-->>C: 500
    Note over C,D: 1 client request becomes up to 27 DB calls once the client retries 3x too
```

Mitigations, all of which you should be able to implement:

1. **Retry at one layer only** (usually the outermost layer that has the deadline, or the layer adjacent to the
   failing hop), not every layer.
2. **Retry budgets**: allow retries only up to a fraction of recent *requests* (for example 10% of
   successful traffic; Google SRE describes per-request limits plus per-client ratio budgets; Envoy supports
   a retry budget as a percentage of active requests with a minimum concurrency). With a 10% budget the
   worst-case amplification is 1.1x, not 27x.
3. **Exponential backoff with jitter**: wait random(0, min(cap, base x 2^attempt)) ("full jitter"; AWS
   Architecture Blog, "Exponential Backoff and Jitter", Marc Brooker, 2015, which compared jitter strategies
   and found full jitter reduced total calls and completion time in contention simulations).
4. **Only retry what is safe**: connection failures before sending, 503 with Retry-After, and idempotent
   requests (GET, PUT, DELETE; POST only with an idempotency key). Never blindly retry after a timeout on a
   non-idempotent call: the first attempt may have succeeded (module 08 returns to this).
5. **Deadline propagation**: retries must fit within the *remaining* deadline; do not start an attempt that
   cannot finish.

At the balancer: `retry-on` conditions (HAProxy `retries 3` with `option redispatch` sends a retry to a
*different* server; nginx `proxy_next_upstream error timeout http_502` and `proxy_next_upstream_tries 2`,
note nginx by default does not retry non-idempotent methods after the request was sent) should be narrow and
budgeted. "Retry on 500" at the LB is how a bad deploy returns twice the load to the broken version.

### 14.2 Timeouts

* Every network call needs a **connect timeout** (short: tens to hundreds of ms in-datacenter) and a
  **total/read timeout** derived from the SLO, not left at the default (many libraries default to infinite).
* **Timeouts must nest**: client > gateway > service > dependency, each leaving room for its callee's retry
  or the caller times out first while the callee keeps working (orphaned work).
* **Idle timeouts** differ between layers (nginx `proxy_read_timeout` default 60 s; cloud LBs: ALB idle 60 s
  default): mismatch means a connection one side thinks is alive was closed by the other, giving
  sporadic resets. Rule: **the server's keep-alive idle timeout should exceed the balancer's** upstream idle
  timeout (the classic 502 source on ALB with a Node.js default of 5 s).

### 14.3 Hedged requests

Dean and Barroso, "The Tail at Scale" (CACM, 2013). If a request has not completed by the p95 latency, send a
duplicate to another backend and take the first answer (cancel the other). Costs about 5% extra load by
construction (only the slowest 5% are duplicated), and cuts the tail dramatically when slowness is
*independent* per backend. The paper reports that in a Bigtable benchmark, hedging after 10 ms cut the 99.9th
percentile for reading 1,000 keys from about 1,800 ms to 74 ms with about 2% more requests (their figures; treat as approximate). **Tied requests** send to two backends at once with
cancellation messages, so duplicate work is bounded.

Why tail latency matters in fan-out: if a request touches N backends in parallel and each is slow (above its
own p99) 1% of the time, the user sees a slow answer with probability 1 - 0.99^N: **63% for N = 100**, 10% for
N = 10. Fan-out makes p99 into the median.

Hedging rules: only for idempotent reads; keep the hedge delay >= p95 so extra load stays small; hedge to a
*different* backend; **count hedges against the retry budget**; disable under overload (when the whole
fleet is slow, hedging doubles load for no benefit). Hedging cures *slow backend* problems, not *slow
fleet* problems.

## 15. WebSocket and long-lived connections

WebSockets begin as an HTTP/1.1 `Upgrade` request (response 101) and then become a bidirectional byte pipe
for minutes to days. Consequences for balancing:

* **Balancing happens once**, at the handshake. Load afterwards is determined by *connection count and
  per-connection message rate*, not request rate. Use least-connections or p2c on connection counts; round
  robin drifts because connections have wildly different lifetimes.
* **Proxy timeouts kill idle sockets**: nginx `proxy_read_timeout` defaults to 60 s, so a quiet socket is cut
  unless you raise it or send **ping/pong** frames (RFC 6455) every 20-30 s; this also keeps NAT and cloud
  LB idle timers alive.
* **Deploys and scale-in are reconnect storms.** Draining 50,000 sockets by closing them at once makes 50,000
  clients reconnect immediately, each costing a TLS handshake plus auth plus state sync (about 2-5 ms CPU,
  approximate: 100-250 core-seconds). Drain gradually: close connections at a controlled rate (for example 1%
  per 10 s) with close code 1001 ("going away"), and make the client reconnect with **exponential backoff plus
  jitter**.

## 16. Multi-region routing

Goals: lower latency (nearest region), availability (survive a region loss), compliance (data residency),
capacity (spread load). Mechanisms, in the order a request meets them: **GeoDNS / latency-based DNS** (client
resolver location, not user location, is what DNS sees: public resolvers like 8.8.8.8 hide it unless EDNS
Client Subnet is used) -> **anycast** (BGP picks nearest announcing site; a BGP path change mid-connection
can re-route packets of an established TCP connection to another site, which resets it, so anycast is usually
used for short-lived flows, UDP/DNS, or with a terminating edge that then uses stable connections to origins)
-> **regional L7 tier** -> **cross-region failover policy**.

Design decisions with numbers:

* **Active-active vs active-passive.** Active-passive: the standby is cold or warm, failover requires data
  to be present (replication lag = data loss, RPO) and capacity (the standby must carry 100% of load, so
  must be pre-scaled or autoscale faster than the failover surge). Active-active: both serve; each region
  must be able to absorb the other's traffic, so run at <= 50% each for a 2-region N+1 (or 66% for three
  regions, any one can fail). The data layer decides: multi-region writes need conflict resolution or a
  single-writer-per-key design (module 09/10).
* **Latency geography.** Speed of light in fibre is about 200,000 km/s (5 microseconds per km one way): New
  York to Frankfurt (about 6,200 km) is at least 31 ms one way, 62 ms RTT physics floor (real ones: about 80-90
  ms). A cross-region call in the middle of a request that makes 20 sequential calls costs 1.7 s. Keep
  request paths in-region and replicate asynchronously.

## 17. Rust examples

All snippets are std-only, edition 2024, and were compiled and run with `rustc --edition 2024` while writing
this lesson. They illustrate mechanisms, not production code (no concurrency control around the algorithms
beyond what is shown).

### 17.1 Power of two choices

Selects among healthy backends with two uniformly random distinct candidates and picks the lower in-flight
count. The distinct-second-candidate trick (sample from n-1 and remap a collision to the last element) avoids
rejection loops.

```rust
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// xorshift64*: tiny PRNG so the example is std-only.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545F4914F6CDD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 11) % n as u64) as usize
    }
}

struct Backend {
    in_flight: AtomicU32,
    served: AtomicU64,
    healthy: bool,
}

/// Power of two choices over the healthy subset. Returns an index.
fn pick_p2c(backends: &[Backend], rng: &mut Rng) -> Option<usize> {
    let healthy: Vec<usize> = (0..backends.len()).filter(|&i| backends[i].healthy).collect();
    match healthy.len() {
        0 => None,
        1 => Some(healthy[0]),
        n => {
            let a = healthy[rng.below(n)];
            // Sample the second candidate from the remaining n-1 so a != b.
            let mut b = healthy[rng.below(n - 1)];
            if b == a {
                b = healthy[n - 1];
            }
            let (la, lb) = (
                backends[a].in_flight.load(Ordering::Relaxed),
                backends[b].in_flight.load(Ordering::Relaxed),
            );
            Some(if la <= lb { a } else { b })
        }
    }
}

fn main() {
    let backends: Vec<Backend> = (0..8)
        .map(|_| Backend { in_flight: AtomicU32::new(0), served: AtomicU64::new(0), healthy: true })
        .collect();
    let mut rng = Rng(0x9E3779B97F4A7C15);
    // Closed toy model: each step one request arrives and one random in-flight request finishes.
    for _ in 0..50_000 {
        let i = pick_p2c(&backends, &mut rng).unwrap();
        backends[i].in_flight.fetch_add(1, Ordering::Relaxed);
        backends[i].served.fetch_add(1, Ordering::Relaxed);
        let j = rng.below(backends.len());
        if backends[j].in_flight.load(Ordering::Relaxed) > 0 {
            backends[j].in_flight.fetch_sub(1, Ordering::Relaxed); // toy: single thread
        }
    }
    let max = backends.iter().map(|b| b.in_flight.load(Ordering::Relaxed)).max().unwrap();
    println!("max in-flight after run: {max}");
}
```

### 17.2 Token bucket with lazy refill

Time is passed in as a parameter (never call `Instant::now()` inside the algorithm: you lose testability).
`try_acquire` returns the exact wait for `Retry-After`.

```rust
use std::time::{Duration, Instant};

/// Token bucket with lazy refill. Tokens are f64 so fractional refill is exact.
struct TokenBucket {
    capacity: f64,
    rate_per_sec: f64,
    tokens: f64,
    last: Instant,
}

impl TokenBucket {
    fn new(capacity: f64, rate_per_sec: f64, now: Instant) -> Self {
        Self { capacity, rate_per_sec, tokens: capacity, last: now }
    }

    /// Ok(()) if admitted; Err(wait) with the time until `cost` tokens exist.
    fn try_acquire(&mut self, cost: f64, now: Instant) -> Result<(), Duration> {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.rate_per_sec).min(self.capacity);
        self.last = now;
        if self.tokens >= cost {
            self.tokens -= cost;
            Ok(())
        } else {
            Err(Duration::from_secs_f64((cost - self.tokens) / self.rate_per_sec))
        }
    }
}

fn main() {
    let t0 = Instant::now();
    let mut tb = TokenBucket::new(10.0, 5.0, t0);
    let burst = (0..15).filter(|_| tb.try_acquire(1.0, t0).is_ok()).count();
    assert_eq!(burst, 10); // the burst allowance, then empty
    let wait = tb.try_acquire(1.0, t0).unwrap_err();
    assert!((wait.as_secs_f64() - 0.2).abs() < 1e-9); // 1 token / 5 per s
    // After 1 s, 5 tokens are back.
    let t1 = t0 + Duration::from_secs(1);
    let ok = (0..10).filter(|_| tb.try_acquire(1.0, t1).is_ok()).count();
    assert_eq!(ok, 5);
    println!("burst={burst} retry_after={:.1}s refilled={ok}", wait.as_secs_f64());
}
```

### 17.3 Sliding window counter

The estimate prev x (1 - elapsed) + cur removes the fixed-window boundary burst: 100 requests at the end of
one window leave essentially no allowance at the start of the next.

```rust
/// Sliding window counter: weighted sum of previous and current fixed windows.
/// Time is in milliseconds so the example is deterministic.
struct SlidingWindowCounter {
    limit: u64,
    window_ms: u64,
    cur_start: u64,
    cur: u64,
    prev: u64,
}

impl SlidingWindowCounter {
    fn new(limit: u64, window_ms: u64) -> Self {
        Self { limit, window_ms, cur_start: 0, cur: 0, prev: 0 }
    }

    fn allow(&mut self, now_ms: u64) -> bool {
        let start = now_ms - now_ms % self.window_ms;
        if start != self.cur_start {
            // One window ago keeps its count; anything older is zero.
            self.prev = if start == self.cur_start + self.window_ms { self.cur } else { 0 };
            self.cur = 0;
            self.cur_start = start;
        }
        let elapsed = (now_ms - start) as f64 / self.window_ms as f64;
        let estimate = self.prev as f64 * (1.0 - elapsed) + self.cur as f64;
        if estimate + 1.0 <= self.limit as f64 {
            self.cur += 1;
            true
        } else {
            false
        }
    }
}

fn main() {
    let mut l = SlidingWindowCounter::new(100, 60_000);
    // 100 requests at t=59.9 s of window 0: all admitted.
    let a = (0..100).filter(|_| l.allow(59_900)).count();
    // 200 ms later (window 1, 0.3% elapsed): estimate ~ 99.7 + cur, so almost none pass.
    let b = (0..100).filter(|_| l.allow(60_100)).count();
    // A fixed window would have admitted all 100 again (a 2x burst across the boundary).
    println!("window0={a} just-after-boundary={b}");
    assert_eq!(a, 100);
    assert!(b <= 1);
}
```

### 17.4 Smooth weighted round robin

nginx's algorithm: add each peer's weight to its running `current`, choose the largest, subtract the total
from the chosen. Interleaves instead of bursting.

```rust
/// Smooth weighted round robin (the algorithm nginx uses for `weight=`).
/// Each pick: current += weight for all; choose max current; chosen.current -= total.
struct Peer {
    name: &'static str,
    weight: i64,
    current: i64,
}

struct SmoothWrr {
    peers: Vec<Peer>,
}

impl SmoothWrr {
    fn new(spec: &[(&'static str, i64)]) -> Self {
        Self { peers: spec.iter().map(|&(name, weight)| Peer { name, weight, current: 0 }).collect() }
    }

    fn next(&mut self) -> &'static str {
        let total: i64 = self.peers.iter().map(|p| p.weight).sum();
        for p in &mut self.peers {
            p.current += p.weight;
        }
        let mut best = 0;
        for i in 1..self.peers.len() {
            if self.peers[i].current > self.peers[best].current {
                best = i; // strict >: ties go to the earlier peer
            }
        }
        self.peers[best].current -= total;
        self.peers[best].name
    }
}

fn main() {
    let mut w = SmoothWrr::new(&[("a", 5), ("b", 1), ("c", 1)]);
    let seq: Vec<_> = (0..7).map(|_| w.next()).collect();
    println!("{}", seq.join(" "));
    // Same 5:1:1 proportions as naive WRR, but 'a' is interleaved, not 5 in a row.
    assert_eq!(seq.iter().filter(|&&s| s == "a").count(), 5);
    assert!(!seq.join("").contains("aaaaa"));
}
```

### 17.5 Maglev table population

The idea from section 4.1. Note the evenness (slots per backend differ by at most 1) and the tiny extra
disruption.

```rust
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

fn h(s: &str, salt: u64) -> u64 {
    let mut x = DefaultHasher::new();
    salt.hash(&mut x);
    s.hash(&mut x);
    x.finish()
}

/// Maglev table population (Eisenbud et al., NSDI 2016). `m` should be prime and >> backends.
fn build_table(backends: &[&str], m: usize) -> Vec<usize> {
    let n = backends.len();
    // Each backend gets a permutation of 0..m defined by (offset, skip).
    let offset: Vec<usize> = backends.iter().map(|b| (h(b, 1) % m as u64) as usize).collect();
    let skip: Vec<usize> = backends.iter().map(|b| (h(b, 2) % (m as u64 - 1) + 1) as usize).collect();
    let mut next = vec![0usize; n];
    let mut table = vec![usize::MAX; m];
    let mut filled = 0;
    while filled < m {
        for i in 0..n {
            // Take backend i's next preferred slot that is still free.
            let mut c = (offset[i] + next[i] * skip[i]) % m;
            while table[c] != usize::MAX {
                next[i] += 1;
                c = (offset[i] + next[i] * skip[i]) % m;
            }
            table[c] = i;
            next[i] += 1;
            filled += 1;
            if filled == m {
                break;
            }
        }
    }
    table
}

fn main() {
    let m = 65_537; // prime
    let before = build_table(&["b1", "b2", "b3", "b4", "b5"], m);
    let after = build_table(&["b1", "b2", "b3", "b4"], m); // b5 removed
    let mut counts = [0usize; 5];
    for &i in &before {
        counts[i] += 1;
    }
    // Slots that belonged to surviving backends but changed owner = unnecessary disruption.
    let moved_survivors = (0..m).filter(|&s| before[s] != 4 && before[s] != after[s]).count();
    println!("slots per backend: {counts:?}");
    println!("surviving-backend slots remapped: {:.2}%", 100.0 * moved_survivors as f64 / m as f64);
    let (lo, hi) = (counts.iter().min().unwrap(), counts.iter().max().unwrap());
    assert!(*hi - *lo <= 1); // Maglev's fill gives near-perfect evenness
}
```

## 18. Failure modes at a glance

| Symptom | Metrics to look at | Likely cause | Mitigation |
|---|---|---|---|
| One backend p99 high, others fine, fleet p99 bad | per-backend latency and in-flight | round robin to a degraded node | p2c / least-conn, outlier ejection, peak EWMA |
| Errors spike for 5-10 s on every deploy | 502/503/resets aligned with deploy times | no drain; endpoint removal race; keep-alive close race | drain, preStop sleep, `Connection: close`, tune idle timeouts |
| All backends ejected at once | health check failures coincide | deep health check depending on shared dependency | shallow readiness, panic threshold |
| Dependency never recovers after a blip | request rate to dependency > 2x normal | retry amplification, metastable state | retry budget, backoff with jitter, shed at the dependency |
## 19. Labs and project map

Detailed instructions live in `labs.md` and `project.md`. All use `sdm backend`, `sdm load http`, `sdm proxy`,
`sdm sim queue`, and the `haproxy.yml` and `nginx.yml` stacks (ports 8080/8404 and 8081).

| Lab | Topic | What it proves |
|---|---|---|
| 1 | Four `sdm` backends behind HAProxy and nginx: baseline, stats, headers | You can read the balancer's stats and attribute requests to backends via `X-Backend` |
| 2 | Algorithms under heterogeneous backends (one slow, one flaky) | RR capacity is n x weakest; least-conn and p2c recover most of the sum (section 4.3) |
| 3 | Health-check tuning (`inter`, `fall`, `rise`, timeouts) | the detection-time formula, and the false-positive cost of aggressive settings |
| 4 | Kill a backend under load; measure the error window | failed = (lambda/n) x detection time; passive checks and retries shrink it |
| 5 | p2c vs RR vs least-conn in a small simulator you write, checked against `sdm sim queue` | the exponential improvement of two choices; herding with stale information |
| 6 | Rate limiter experiments: implement token bucket and sliding window, burst behavior | boundary burst of fixed windows; Retry-After accuracy |
| 7 | Retry storm reproduction | a^d amplification; a retry budget removes the metastable state |
| 8 | Canary rollout with weights, including a bad canary | detection power vs canary fraction (section 13) |
| 9 | Connection draining | zero-error deploy versus the naive restart |

**Project:** build an L7 load balancer (any language) to a written specification: pluggable algorithms (RR,
WRR, least-connections, p2c, consistent hash), active and passive health checks with slow start, graceful drain,
per-client rate limiting, and a metrics endpoint. Prove it with a scripted failure-injection suite driven by
`sdm`, and write the design document with capacity numbers (max rps per core, error window per failure
type).

## 20. Day-by-day plan (1.5-3 h per day; 8 days)

| Day | Read | Do | Output |
|---|---|---|---|
| 1 | sections 1-4 | Lab 1 (baseline) and Lab 2 (algorithms under heterogeneous backends) | measured capacity under RR vs least-conn; table of per-backend shares |
| 2 | sections 4.2-4.4, 5 | Lab 5 (p2c simulator); drills on queueing numbers in `drills.md` | simulation plot of max load vs n for d = 1, 2, 3 |
| 3 | section 6 | Lab 3 (health checks) and Lab 4 (kill a backend) | measured error window vs the formula |
| 4 | sections 7-9 | Lab 9 (draining); sketch three topologies for a given system in `drills.md` | zero-error drain demonstration; topology diagrams from memory |
| 5 | section 10 | Lab 6 (rate limiters) | implemented token bucket and sliding window with a burst test |
| 6 | sections 11-12, 14 | Lab 7 (retry storm); shedding drills | storm reproduced, then removed with a budget |
| 7 | sections 13, 15, 16 | Lab 8 (canary) | rollout log with gates; WebSocket drain plan |
| 8 | project.md, review.md | project milestone 1-2 (core proxy plus algorithms); self-check questions | working proxy; list of open questions |

Continue the project (health, drain, rate limit, test suite, design doc) over a further 3-5 sessions before
moving to module 08. Run `review.md` last and score yourself against the rubric.

## 21. Anti-patterns and interview traps

* **"Round robin is fine."** True only for homogeneous backends and uniform requests. Quote the n x weakest
  capacity result (section 4.3).
* **Least connections across many balancer instances, no slow start.** Herding plus new-node stampede.
* **A health check that tests the database.** Fleet-wide ejection on a dependency blip.
* **Retries at every layer.** a^d amplification. The answer is a budget at one layer.
* **Unbounded queues "to absorb bursts".** Overload becomes latency, then timeouts, then zero goodput.
* **Sticky sessions instead of fixing state.** Pins load, loses sessions, blunts autoscaling.
* **IP as the only rate-limit key.** NAT and rotating attackers break it in both directions.
* **GET-then-SET rate limiting in Redis.** Racy. Use an atomic script.
* **Autoscaling on CPU for an I/O-bound service**, or on latency during a downstream outage.
* **"We have two balancers" at 70% each.** That is not N+1.
* **A 1% canary on 10 rps.** Statistically blind (section 13).
* **Restarting without draining**, and **closing all WebSockets at once** at deploy time.
* **Hedging during overload.** Doubles load when every backend is already slow.

Interview traps: (1) "how would you load balance X?" starts with *what the state is and what the failure
model is*, not "round robin"; (2) "what happens when a backend dies?" must cover detection time, in-flight
requests, retry safety and survivor headroom (N/(N-1)); (3) "design a rate limiter" needs algorithm, key,
distributed atomicity, failure policy, response semantics (429, Retry-After) and shadow rollout; (4) always name
the layer (L4 or L7) you are reasoning at; (5) quantify: Little's law, sample sizes, reconnect-storm CPU.

## 22. Further reading

* Martin Kleppmann, *Designing Data-Intensive Applications* (2017): request routing, timeouts, unbounded delays.
* Betsy Beyer et al. (eds.), *Site Reliability Engineering* (Google, 2016): "Load Balancing at the Frontend",
  "Load Balancing in the Datacenter", "Handling Overload", "Addressing Cascading Failures".
* Michael T. Nygard, *Release It!* (2nd ed., 2018): timeouts, circuit breakers, bulkheads, load shedding.
* Jeffrey Dean and Luiz Andre Barroso, "The Tail at Scale", Communications of the ACM, 2013.
* Daniel E. Eisenbud et al., "Maglev: A Fast and Reliable Software Network Load Balancer", NSDI 2016.
* David Karger et al., "Consistent Hashing and Random Trees", STOC 1997; Vahab Mirrokni, Mikkel Thorup,
  Morteza Zadimoghaddam, "Consistent Hashing with Bounded Loads", SODA 2018; John Lamping and Eric Veach,
  "A Fast, Minimal Memory, Consistent Hash Algorithm", 2014.
* Michael Mitzenmacher, "The Power of Two Choices in Randomized Load Balancing", IEEE TPDS 2001, and "How
  Useful Is Old Information?", IEEE TPDS 2000; Yossi Azar, Andrei Broder, Anna Karlin, Eli Upfal, "Balanced
  Allocations", SIAM J. Computing 1999.
* Kathleen Nichols and Van Jacobson, "Controlling Queue Delay", ACM Queue, 2012; Ben Maurer, "Fail at Scale",
  ACM Queue, 2015.
* Amazon Builders' Library: "Timeouts, retries, and backoff with jitter"; "Using load shedding to avoid
  overload"; "Fairness in multi-tenant systems". Marc Brooker, "Exponential Backoff And Jitter", AWS
  Architecture Blog, 2015.
* Paul Tarjan, "Scaling your API with rate limiters", Stripe engineering blog, 2017.
* Nathan Bronson et al., "Metastable Failures in Distributed Systems", HotOS 2021.
* IETF: RFC 5798 (VRRP v3), RFC 6585 (429), RFC 9110 (HTTP Semantics, Retry-After), RFC 6455 (WebSocket).
* Product documentation: HAProxy Configuration Manual, nginx `ngx_http_upstream_module` and
  `ngx_http_limit_req_module`, Envoy load balancing, outlier detection and retry documentation, Kubernetes HPA.
