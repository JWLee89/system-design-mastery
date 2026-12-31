# Glossary

Precise working definitions, alphabetical. Where a term has several meanings in the wild, the meaning used in this
curriculum is given. Terms in the form "A (B)" list an alternate name.

## A

**ACID**: Atomicity, Consistency, Isolation, Durability; the transactional guarantees of a database. The "C" is an application-level invariant that the other three help preserve; it is not the same as distributed "consistency".

**Active-active**: Multiple sites or nodes accept traffic simultaneously. Requires conflict handling for writes to shared data.

**Active-passive**: One node serves; a standby takes over on failure. Failover time and data loss (RPO) are the design questions.

**Admission control**: Rejecting or deferring work at the edge when a system lacks capacity, so accepted work still meets its latency objective.

**Amplification (read, write, space)**: Ratio of physical work (bytes read, bytes written, bytes stored) to logical work. Central to comparing B-trees and LSM trees.

**Anti-entropy**: Background process that compares and repairs divergent replicas (for example with Merkle trees).

**API gateway**: A reverse proxy at the edge of a set of services that handles cross-cutting concerns such as authentication, rate limiting, routing and request transformation.

**Append-only log**: A sequence of records written only at the end. The basis of write-ahead logs, replication streams and Kafka-style brokers.

**At-least-once delivery**: A message is delivered one or more times; duplicates are possible, loss is not. Requires idempotent or deduplicating consumers.

**At-most-once delivery**: A message is delivered zero or one times; loss is possible, duplicates are not.

**Availability**: The fraction of time (or requests) a system performs its function correctly. Expressed in nines; see CHEATSHEET.md. In CAP, "availability" means every non-failing node answers every request, a stricter and different notion.

## B

**B-tree (B+tree)**: Balanced, page-oriented tree index with high fanout (hundreds of keys per page). In B+trees all values live in leaves, which are linked for range scans. Reads cost O(log_f N) page accesses.

**Backpressure**: A signal from a slow consumer to a producer to slow down, preventing unbounded queue growth. Forms include blocking, bounded queues with rejection, and credit-based flow control.

**Backoff (exponential)**: Increasing delay between retries (for example 100 ms, 200 ms, 400 ms). Almost always combined with jitter.

**Bandwidth**: Maximum data rate of a link, in bits per second. Distinct from latency; the bandwidth-delay product is the data in flight needed to fill the pipe.

**Batch processing**: Processing a bounded dataset in jobs, optimized for throughput over latency.

**Blast radius**: The portion of users or functionality affected by a failure. Cells, shards and bulkheads reduce it.

**Blue-green deployment**: Two identical environments; traffic switches from the old (blue) to the new (green) at once, with fast rollback.

**Bloom filter**: Probabilistic set-membership structure with no false negatives and tunable false positives. Used by LSM trees to skip SSTables.

**Bulkhead**: Isolation of resources (thread pools, connection pools, queues) per dependency or tenant so one failure cannot exhaust shared capacity.

**Burn rate**: How fast an error budget is being consumed relative to the rate that would exactly exhaust it over the SLO window. Burn rate 1 means on-pace to hit zero at the window end.

## C

**Cache-aside (lazy loading)**: The application checks the cache; on a miss it reads the database and populates the cache. Writes update the database and invalidate or update the cache.

**Cache stampede (thundering herd, dogpile)**: Many concurrent requests miss on the same expired or absent key and all hit the backing store.

**Canary release**: Routing a small fraction of traffic to a new version and comparing health metrics before widening.

**CAP theorem**: During a network partition, a replicated system must choose between consistency (linearizability) and availability for operations on the partitioned side. It says nothing about behavior without partitions (see PACELC).

**Capacity planning**: Forecasting demand and provisioning resources with headroom so SLOs are met at peak and during failure of a defined number of units.

**CAS (compare-and-swap)**: Atomic conditional update: set to new if the current value equals expected. Foundation of lock-free algorithms and optimistic concurrency.

**CDC (change data capture)**: Streaming a database's committed changes (usually from its log) to other systems.

**CDN (content delivery network)**: Geographically distributed caches (points of presence) that serve content near users and absorb origin load.

**Cell-based architecture**: Partitioning the whole stack into independent, identical cells, each serving a subset of tenants, so failures are contained to one cell.

**Checkpoint**: A durable snapshot of state (or a marker of progress) so recovery need not replay all history.

**Circuit breaker**: A guard that stops calls to a failing dependency after a threshold (open), then probes (half-open) and resumes (closed) on success.

**Clock skew**: Difference between two clocks at the same instant. Drift is the rate at which a clock diverges.

**Cold start**: The latency penalty and reduced hit ratio of a newly started instance or empty cache.

**Commit protocol**: A procedure by which participants agree to make a transaction's effects permanent (for example two-phase commit).

**Compaction**: Merging and rewriting immutable files (SSTables) to discard overwritten and deleted data and bound read amplification.

**Composite index**: An index on multiple columns. Column order matters: it serves queries on a leftmost prefix.

**Concurrency control**: Mechanisms that keep concurrent transactions correct: locking (pessimistic), MVCC, optimistic validation.

**Connection pool**: A bounded set of reusable connections to a resource, avoiding per-request setup cost and capping load on the resource.

**Consensus**: Getting a group of nodes to agree on a single value (or sequence of values) despite failures. Paxos and Raft are the classic algorithms.

**Consistency model**: The contract about which orderings of reads and writes clients can observe (linearizable, sequential, causal, eventual, and so on).

**Consistent hashing**: A hashing scheme in which adding or removing a node moves only about 1/N of the keys, typically via a hash ring with virtual nodes.

**Consumer group**: A set of consumers that share the partitions of a topic so each message is processed by one member of the group.

**Coordinated omission**: A load-testing flaw where a slow response delays the next scheduled request, hiding the queueing that real clients would experience. Avoided by open-loop generators that measure from the intended send time.

**CQRS**: Command Query Responsibility Segregation. Separate models (and often stores) for writes and reads, usually joined by events.

**CRDT**: Conflict-free replicated data type. A structure whose merge operation is commutative, associative and idempotent, so replicas converge without coordination.

**Critical path**: The chain of dependent operations that determines end-to-end latency.

**Cursor pagination (keyset)**: Paging by "after this key" rather than by offset. Stable under inserts and O(log N) per page with an index.

## D

**Dead-letter queue (DLQ)**: A holding queue for messages that repeatedly fail processing, so they do not block the main flow and can be inspected.

**Deadlock**: Two or more transactions or threads each wait for a lock the other holds. Databases detect and abort one.

**Denormalization**: Deliberately storing redundant data to avoid joins or speed reads, at the cost of write complexity and risk of inconsistency.

**Dirty read**: Reading another transaction's uncommitted changes.

**Distributed transaction**: A transaction spanning several independent data stores. Options: two-phase commit, sagas, or avoiding it by design.

**DNS TTL**: The time a resolver may cache a DNS answer. Lower TTL gives faster failover and more query load.

**Durability**: Once committed, data survives crashes. Usually means the log record was flushed (fsync) to stable storage or replicated.

## E

**Eventual consistency**: If no new writes occur, all replicas converge to the same value eventually. No bound on "eventually" is implied unless stated.

**Event sourcing**: Storing the sequence of state-changing events as the source of truth; current state is a fold over events.

**Exactly-once (effectively-once)**: Observable effects happen once, achieved by at-least-once delivery plus idempotent or transactional processing. True exactly-once delivery over an unreliable network is impossible.

**Error budget**: The allowed unreliability implied by an SLO: 1 minus the target (for example 0.1% for a 99.9% SLO), spent by outages, errors and risky releases.

**Event loop**: A single-threaded dispatcher that multiplexes many non-blocking I/O operations (epoll, kqueue).

## F

**Failover**: Switching from a failed component to a standby. Characterized by detection time, promotion time and data loss.

**Failure detector**: A component that suspects crashed nodes, typically via heartbeats and timeouts. In asynchronous networks it cannot be both perfectly accurate and complete.

**Fan-out (on write / on read)**: Delivering one item to many consumers. In feed systems: fan-out on write pushes to followers' timelines at post time; fan-out on read assembles at read time.

**Fencing token**: A monotonically increasing number issued with a lock or lease; storage rejects operations bearing an older token, protecting against stale lock holders.

**Feature flag**: A runtime toggle that separates deployment from release and enables gradual rollout and kill switches.

**Foreign key**: A column (or set) referencing the primary key of another table, enforcing referential integrity.

**FLP impossibility**: Fischer, Lynch and Paterson (1985): in a purely asynchronous system, no deterministic consensus algorithm can guarantee termination if even one process may crash. Practical algorithms use timeouts or randomness.

**Full-text search**: Retrieval over tokenized text using an inverted index with relevance ranking.

## G

**Garbage collection pause**: A stop-the-world or concurrent-collector delay in a managed runtime that appears as a latency spike or false failure suspicion.

**Gossip protocol**: Nodes periodically exchange state with random peers, spreading information epidemically in O(log N) rounds.

**Graceful degradation**: Reducing functionality (stale data, fewer features) rather than failing entirely under stress or partial failure.

**Graceful shutdown (connection draining)**: Stop accepting new work, finish in-flight requests, then exit.

**Group commit**: Batching the fsync of multiple transactions' log records into one disk flush for throughput.

**gRPC**: An RPC framework using HTTP/2 and Protocol Buffers, with streaming and deadlines.

## H

**Happens-before**: Lamport's partial order on events: A happens-before B if A precedes B in the same process, A is a send and B its receive, or by transitivity. Unordered events are concurrent.

**Hash partitioning**: Assigning a key to a partition by hash(key) mod N or a hash range. Even load, no range scans.

**Head-of-line blocking**: A slow item at the front of a queue or connection delays everything behind it (HTTP/1.1 pipelining, TCP streams under HTTP/2).

**Health check**: A probe that determines whether an instance should receive traffic. Liveness answers "restart me?", readiness answers "send me traffic?".

**Heartbeat**: A periodic message indicating a node is alive.

**Hedged request**: Sending a duplicate request after a delay (often the p95) and using the first response, to cut tail latency at the cost of extra load.

**Hinted handoff**: Writing to a stand-in node while the intended replica is down, to be forwarded on recovery (Dynamo-style).

**Horizontal scaling (scale out)**: Adding more machines. Requires partitioning or replication of state.

**Hot key / hot shard**: A key or partition receiving disproportionate traffic, limiting scalability regardless of cluster size.

**HTTP/2, HTTP/3**: HTTP/2 multiplexes streams over one TCP connection (HOL blocking at TCP level remains). HTTP/3 runs over QUIC (UDP), with independent streams and faster connection setup.

## I

**Idempotency**: An operation is idempotent if applying it multiple times has the same effect as once. HTTP PUT and DELETE are defined idempotent; POST is not, unless an idempotency key is used.

**Idempotency key**: A client-supplied unique identifier for an operation that lets the server detect and discard retries.

**Index (covering)**: An index that contains every column a query needs, allowing an index-only scan without visiting the table.

**Inverted index**: Map from term to the list of documents containing it (postings list). Basis of full-text search.

**Isolation level**: The degree to which concurrent transactions are insulated: read uncommitted, read committed, repeatable read, snapshot isolation, serializable. See CHEATSHEET.md for the anomaly matrix.

## J

**Jitter**: Randomness added to delays (retry backoff, cache TTLs, cron schedules) to avoid synchronized spikes. Also, in networking, variation in packet latency.

**Join (nested loop, hash, merge)**: Algorithms for combining rows from two relations. Nested loop is good with an index on the inner side; hash join for large unsorted inputs; merge join for pre-sorted inputs.

## K

**Kafka-style log**: A partitioned, replicated, append-only commit log from which consumers read at their own offsets and which retains messages for a period regardless of consumption.

**Keyspace**: The set of all possible keys; in sharding, the space divided among partitions.

## L

**Lamport clock**: A logical counter that increments on each event and takes max(local, received)+1 on receipt, giving a total order consistent with happens-before (but not able to detect concurrency).

**Latency**: Time between a request and its response. Report as percentiles (p50, p99), not just averages. Service time excludes queueing; response time includes it.

**Lease**: A time-bound grant of authority (lock, leadership). It expires automatically, so a crashed holder cannot block others forever. Needs bounded clock drift and ideally fencing.

**Leader election**: Choosing one node to coordinate or accept writes. Done via consensus or a coordination service.

**Leaderless replication**: Any replica accepts writes; reads and writes use quorums (Dynamo, Cassandra).

**Leaky bucket**: A rate limiter that drains a queue at a constant rate; excess requests overflow (or are delayed).

**Linearizability**: Every operation appears to take effect atomically at some instant between its invocation and response, consistent with real-time order. The strongest single-object consistency model.

**Little's law**: L = lambda x W: average number in a system equals arrival rate times average time in system. Holds for any stable system regardless of distribution.

**Load balancer (L4, L7)**: Distributes requests across backends. L4 balances TCP/UDP connections; L7 understands HTTP and can route by path, header or cookie.

**Load shedding**: Deliberately dropping excess or low-priority work to protect the rest.

**Lock (shared, exclusive)**: Shared locks permit concurrent readers; an exclusive lock admits one writer.

**Log-structured merge-tree (LSM tree)**: Storage structure that buffers writes in a memtable, flushes to immutable sorted files (SSTables) and merges them by compaction. Optimizes writes; reads may touch multiple files.

**Long polling**: A client request the server holds open until data is available or a timeout, emulating push.

## M

**M/M/1 queue**: Single server, Poisson arrivals, exponential service times. Mean time in system W = 1 / (mu - lambda); utilization rho = lambda / mu.

**M/M/c queue**: As M/M/1 with c servers; wait probability given by the Erlang C formula.

**Materialized view**: A stored, precomputed query result refreshed on a schedule or incrementally.

**Memtable**: In-memory sorted write buffer of an LSM tree, protected by a write-ahead log.

**Merkle tree**: A tree of hashes in which each node hashes its children, letting two replicas find differing ranges by comparing a few hashes.

**Message broker**: Middleware that routes and stores messages between producers and consumers (RabbitMQ, Kafka, SQS-style).

**Microservices**: An architecture of small, independently deployable services, each owning its data, communicating over the network. Trades in-process simplicity for team autonomy and independent scaling.

**Monotonic reads**: A session never sees data older than what it saw earlier.

**MTBF / MTTR**: Mean time between failures / mean time to repair. Availability is approximately MTBF / (MTBF + MTTR).

**Multi-tenancy**: One system serving multiple customers (tenants) with logical isolation. Models: shared everything, schema per tenant, database per tenant, cell per tenant.

**MVCC**: Multi-version concurrency control. Writers create new row versions; readers see a consistent snapshot without blocking writers. Old versions are reclaimed later (vacuum in Postgres).

## N

**N+1 query problem**: One query to fetch N parents followed by N queries to fetch children. Fixed by joins, batching or prefetching.

**Network partition**: A failure where nodes are alive but cannot communicate across some boundary.

**Noisy neighbor**: A tenant or workload that consumes shared resources and degrades others.

**Normalization (1NF-BCNF)**: Structuring tables to remove redundancy and update anomalies. 3NF/BCNF is the usual target for OLTP; see module 03.

**NoSQL families**: Key-value, document, wide-column, graph (and sometimes time-series and search). Chosen by access pattern, not fashion.

## O

**Observability**: The ability to infer a system's internal state from its outputs (metrics, logs, traces) well enough to debug novel failures.

**OLAP / OLTP**: Analytical (large scans, aggregations, columnar) versus transactional (small, concurrent reads and writes) workloads.

**Open-loop vs closed-loop load**: Open-loop generators send at a scheduled rate regardless of responses (models independent users); closed-loop generators wait for responses before sending (models a fixed pool of clients, and underestimates overload latency).

**Optimistic concurrency control**: Proceed without locks and validate at commit (version number or CAS); retry on conflict. Good at low contention.

**Outbox pattern**: Write the business change and an outgoing event in one local transaction; a relay publishes the outbox rows, giving reliable event emission without distributed transactions.

**Overload**: Offered load exceeds capacity. Without admission control, latency grows without bound and goodput can collapse.

## P

**PACELC**: Extension of CAP (Abadi, 2012): if Partitioned, choose Availability or Consistency; Else, choose Latency or Consistency.

**Paxos**: Lamport's family of consensus protocols. Single-decree Paxos chooses one value; Multi-Paxos orders a log.

**Percentile (p50, p99, p999)**: The value below which that fraction of observations fall. p99 latency of 200 ms means 1% of requests are slower. Percentiles cannot be averaged; merge histograms instead.

**Phantom read**: A repeated range query returns new rows inserted by another committed transaction.

**Pessimistic locking**: Acquire locks before accessing data; blocks conflicting transactions.

**Poison message**: A message that always fails processing and, without a retry limit, blocks or loops a consumer.

**Postmortem (blameless)**: A written analysis of an incident focused on systemic causes and corrective actions, not individuals.

**Primary key**: A column or set uniquely identifying each row, never null.

**Priority inversion / queue priorities**: A low-priority task holding a resource needed by a high-priority one; or priority queues starving lower classes.

**Pub/sub**: Messaging where publishers send to topics and each subscriber receives its own copy.

## Q

**Quorum**: A subset of replicas large enough that any two such subsets intersect. With N replicas, write quorum W and read quorum R, R + W > N guarantees a read overlaps the latest acknowledged write (under assumptions: no sloppy quorum, no concurrent writes).

**QUIC**: A UDP-based, encrypted, multiplexed transport underlying HTTP/3, with 0-RTT or 1-RTT connection setup and per-stream loss recovery.

**Queueing delay**: Time spent waiting for service. Grows nonlinearly as utilization approaches 1.

## R

**Raft**: A consensus algorithm (Ongaro and Ousterhout, 2014) with leader election, log replication and safety via terms and majority quorums, designed to be understandable.

**Rate limiting**: Capping the rate of requests per client or key. Algorithms: fixed window, sliding window, token bucket, leaky bucket.

**Read committed**: Isolation level where each statement sees only data committed before it began. Prevents dirty reads only.

**Read repair**: On a quorum read, detect stale replicas and write the newest value back.

**Read replica**: A copy used to serve reads. With asynchronous replication, reads may be stale (replication lag).

**Read-your-writes**: A client always sees its own earlier writes.

**Rebalancing**: Moving data between nodes after membership changes. Costs network, disk and temporary performance loss.

**Redundancy**: Duplicate components that tolerate failure. Effective only if failures are independent.

**Replication factor**: Number of copies of each piece of data.

**Replication lag**: The delay between a write on the primary and its visibility on a replica.

**Request hedging**: See hedged request.

**Reverse proxy**: A server that accepts client requests and forwards them to backends, providing TLS termination, caching, compression and balancing.

**Retry budget**: A cap on retries as a fraction of total requests (for example 10%), preventing retry storms.

**Retry storm**: Retries from many clients amplify load on a struggling service, deepening the failure.

**RPO / RTO**: Recovery point objective (maximum tolerable data loss, in time) and recovery time objective (maximum tolerable downtime).

**RTT**: Round-trip time between two endpoints.

## S

**Saga**: A sequence of local transactions with compensating actions, used for long-lived workflows across services. Orchestrated (central coordinator) or choreographed (events).

**Scalability**: The ability to handle growing load by adding resources, ideally with throughput proportional to resources. Limited by serial fractions (Amdahl) and coordination (USL).

**Schema migration (expand and contract)**: Changing a schema in backward-compatible steps: add new, write both, backfill, switch reads, remove old.

**Secondary index**: An index on non-primary-key columns. In sharded systems it is local (per shard) or global (partitioned by indexed term).

**Serializability**: The outcome of concurrent transactions equals some serial execution. Strongest isolation level.

**Service discovery**: Mechanism by which clients find service instances (DNS, registry, sidecar).

**Service mesh**: Infrastructure of sidecar proxies handling service-to-service traffic: mTLS, retries, observability, traffic shifting.

**Session affinity (sticky sessions)**: Routing a client's requests to the same backend. Simplifies state, harms balance and failover.

**Shard key**: The attribute that determines which shard holds a row. The most consequential sharding decision.

**Sharding**: Horizontally partitioning data across independent nodes, each owning a subset.

**Sharding, directory-based**: A lookup service maps keys (or ranges) to shards; flexible, but the directory is a dependency.

**Single point of failure (SPOF)**: A component whose failure takes down the whole system.

**SLA / SLO / SLI**: Agreement (contractual, with penalties), objective (internal target) and indicator (the measured quantity). SLIs feed SLOs feed SLAs.

**Sliding window**: A rate-limit or metric technique that counts events over a moving time interval.

**Slow start (TCP)**: Connection begins with a small congestion window and doubles per RTT until loss or threshold; affects short transfers.

**Snapshot isolation**: Each transaction reads a consistent snapshot as of its start. Prevents dirty, non-repeatable and phantom reads in most implementations, but allows write skew.

**Split brain**: Two nodes both believe they are the leader (primary) and accept conflicting writes. Prevented by quorums and fencing.

**SSTable**: Sorted String Table. An immutable, sorted, indexed file of key-value pairs, the on-disk unit of LSM trees.

**Stale read**: Returning a value that has since been overwritten.

**Stateless service**: A service that keeps no request-affecting state between requests locally, so any instance can serve any request.

**Strangler fig pattern**: Incrementally replacing a legacy system by routing functionality to new components over time.

**Streaming (stream processing)**: Continuous processing of unbounded data with event-time semantics, windows and watermarks.

**Strong consistency**: Colloquially linearizability (or serializability for transactions). State which one you mean.

**Sticky leader / leader lease**: A leader that holds a time-limited lease to serve reads locally without a quorum round trip.

## T

**Tail latency**: The high-percentile (p99 and above) latency. Tail latency amplifies with fan-out: a request calling 100 backends sees the max of 100 latencies.

**TCP**: Reliable, ordered byte-stream transport with congestion control. Setup costs one RTT (SYN, SYN-ACK, ACK).

**Throughput**: Work completed per unit time (requests, bytes, transactions per second). Goodput counts only useful, successful work.

**Timeout**: Maximum time to wait for an operation. Every network call needs one; the budget should derive from the caller's deadline.

**Token bucket**: A rate limiter holding tokens refilled at a fixed rate up to a burst capacity; each request consumes a token. Permits bursts.

**TLS**: Transport Layer Security. A full TLS 1.3 handshake adds one RTT on top of TCP; resumption can reduce it.

**Topic / partition / offset**: In log-based brokers: a named stream, its ordered shards, and a consumer's position in a shard. Ordering is guaranteed only within a partition.

**Total order broadcast**: All nodes deliver the same messages in the same order. Equivalent in power to consensus.

**Trace (distributed), span**: A trace is the tree of operations for one request across services; a span is one timed operation in it.

**Transaction**: A group of operations treated as one atomic unit with the isolation and durability guarantees of the system.

**Two-phase commit (2PC)**: A coordinator asks participants to prepare, then to commit or abort. Atomic but blocks if the coordinator fails after prepare.

**Two-phase locking (2PL)**: Acquire all locks before releasing any; ensures serializability, may deadlock.

## U

**Universal Scalability Law**: Gunther's model: C(N) = N / (1 + alpha(N-1) + beta N(N-1)), where alpha is contention and beta is coherency delay. Predicts throughput that can decrease beyond a peak.

**Utilization**: Fraction of time a resource is busy (rho). Keep sustained utilization well below 1 (commonly 50-70% for latency-sensitive services) to bound queueing.

## V

**Vacuum (Postgres)**: Process that reclaims space from dead row versions and updates visibility information.

**Vector clock**: A per-node vector of counters that tracks causality and can detect concurrent updates.

**Vertical scaling (scale up)**: Using a bigger machine. Simple, bounded.

**Virtual node (vnode)**: One of many positions a physical node holds on a consistent hash ring, smoothing load and allowing proportional capacity.

## W

**WAL (write-ahead log)**: Changes are appended to a durable log before being applied to data pages, enabling crash recovery and replication.

**Watermark**: In stream processing, a heuristic stating that no events older than a time T are expected, used to close windows.

**Webhook**: An HTTP callback a service invokes to notify another system of an event. Needs retries, signatures and idempotency.

**WebSocket**: A persistent, full-duplex connection upgraded from HTTP, used for push-style communication.

**Write amplification**: Physical bytes written divided by logical bytes written (index maintenance, page rewrites, compaction).

**Write skew**: Two transactions read overlapping data, make disjoint writes based on what they read, and jointly violate an invariant. Allowed by snapshot isolation.

**Write-back / write-through / write-around**: Cache write policies. Write-through updates cache and store synchronously; write-back updates the cache and flushes later; write-around writes to the store and bypasses the cache.

## Z

**Zero-downtime deployment**: Releasing without user-visible outage, via rolling, blue-green or canary strategies with backward-compatible schemas.

**Zipf distribution**: A heavy-tailed popularity distribution where the k-th most popular item has frequency proportional to 1 / k^s. Models real access patterns: a few hot keys, a long tail.

**ZooKeeper / etcd**: Strongly consistent coordination services (ZAB and Raft respectively) offering small key-value stores with watches, leases and leader election.
