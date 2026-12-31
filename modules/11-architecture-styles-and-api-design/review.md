# Module 11 review: architecture styles and API design

Part 1 is a closed-book self-check: answer each question in two or three sentences, then open the answer. Count a question as missed if the mechanism or the number is wrong, not just the wording. Part 2 has four interview-style prompts; time-box each to 35-45 minutes and score yourself with the rubric. Section references are to `README.md`.

## Part 1. Self-check questions

### 1. What changes when a call crosses a process or host boundary?

<details><summary>Answer</summary>

Latency (about 1-100 ns in-process, 50-200 us on loopback, 0.3-1.5 ms in an AZ, 20-150 ms cross-region; hardware-dependent), failure modes (timeouts, partial failure, duplicates), atomicity (no shared transaction), version skew (the callee may run different code), serialization, debuggability (needs traces) and cost (CPU, cross-AZ transfer). A boundary is a place where you pay on every dimension, so put them where the domain is stable (section 2).
</details>

### 2. State the three formulas used to price a boundary, with one number each.

<details><summary>Answer</summary>

Serial availability: product of availabilities; five services at 99.9% give 99.5% (about 3.6 h per month). Tail amplification: 1 - 0.99^n; n = 100 gives 63%. Retry amplification: (1 + r)^d; two retries at three layers give 27x. Queueing at a new hop: wait = rho/(1 - rho) x service time, so 4x at 80% utilization.
</details>

### 3. What is the defining property of a microservice, and how do you recognize a distributed monolith?

<details><summary>Answer</summary>

Independent deployability: you can ship it without coordinating, and it keeps working when its dependencies are down or at another version. A distributed monolith fails that test: required deploy order, changes across 3+ repos, shared database or shared domain library, synchronous chains of depth 4+ on the main flow, one outage taking the others down, no named owner for a table. The cure is usually merging or giving each service its data and replacing chains with events or local read models.
</details>

### 4. When is a modular monolith the right starting point, and what makes it modular rather than just one codebase?

<details><summary>Answer</summary>

When the domain is unclear, the team is small (a rule of thumb: below roughly 20-30 engineers the platform overhead of services often exceeds the autonomy benefit), and transactions matter. It is modular when boundaries are enforced: a schema per module and a database role per module with grants only on its schema, interface-only calls between modules, IDs rather than cross-module foreign keys, and automated fitness functions that fail the build on violations.
</details>

### 5. What does Conway's law imply for service boundaries, and what is the Inverse Conway Maneuver?

<details><summary>Answer</summary>

A system's structure mirrors the communication structure of the organization that builds it. Three services owned by one team will behave like one system with three repos. The Inverse Conway Maneuver designs the teams you want (stream-aligned, 5-9 people each owning a capability end to end) and lets the architecture follow. Communication paths n(n-1)/2 (435 for 30 people) are what boundaries are meant to cut.
</details>

### 6. Name the data-ownership rule and its practical enforcement in each of A (monolith) and B (services).

<details><summary>Answer</summary>

Each piece of data has exactly one owner, the only writer and the only direct reader; others use the owner's API or events to populate their own copies. In a modular monolith: one schema per module, one role per module, a CI check against cross-schema SQL. In services: a database per service with credentials that cannot connect elsewhere. References across contexts are IDs without foreign keys, plus a reconciliation job; snapshots (such as `unit_price_cents` on an order line) both decouple and are correct.
</details>

### 7. Synchronous versus asynchronous communication: when and what does a queue not solve?

<details><summary>Answer</summary>

Synchronous when the caller needs the answer to proceed (auth, price quote); asynchronous when the work can complete later or fan out (email, indexing, projections). A queue moves overload rather than removing it: if arrivals exceed consumption, the queue and its latency grow without bound, so it needs a bound, a lag alert and a shedding decision. Every synchronous call needs a deadline, bounded jittered retries only for idempotent operations, and a breaker or concurrency limit.
</details>

### 8. Distinguish event notification, event-carried state transfer and event sourcing, and name the outbox problem.

<details><summary>Answer</summary>

Notification: a small "something happened" event, consumers call back (low coupling but hidden control flow and synchronous coupling returns). State transfer: the event carries the data, consumers keep local read models (high availability, duplicated data, eventual consistency). Event sourcing: the log is the source of truth (audit and time travel; schema evolution of immutable history). The outbox problem: committing state and publishing an event atomically; solve it with an outbox table written in the same transaction and a relay (at-least-once), and make consumers idempotent. Dual writes lose events on crash.
</details>

### 9. When is CQRS justified and what does it cost?

<details><summary>Answer</summary>

When read and write shapes diverge strongly (a normalized write model and a joined dashboard) or read scale dwarfs write scale. The strong form has a separate read store fed by events and costs read-your-writes: the read model lags by tens of milliseconds to seconds. Mitigate by returning the written resource, routing the writer's next reads to the primary briefly, or carrying a version token the read side must reach. Not for plain CRUD.
</details>

### 10. REST, gRPC and GraphQL: choose for a public partner API, internal east-west traffic, and a mobile app aggregating six backends.

<details><summary>Answer</summary>

Public partner API: REST/JSON (cacheable, debuggable with curl, universal). Internal service-to-service with many calls: gRPC if the team can operate it (contract-first, deadlines, streaming; remember L4 balancing sends one HTTP/2 connection to one backend, so use L7 or client-side balancing). Mobile aggregating many backends: GraphQL or REST via a BFF; GraphQL needs depth and cost limits, persisted queries, DataLoader batching and cost-based rate limits. The protocol is rarely the bottleneck; a chatty boundary costs more than the 2-5x payload difference.
</details>

### 11. Why is offset pagination a problem at depth and under writes, and what are the requirements of keyset pagination?

<details><summary>Answer</summary>

Offset costs O(offset + n): page 400,000 at size 50 skips about 20 million entries (seconds). Under concurrent inserts or deletes it repeats or skips rows (7 inserts ahead of the position repeat 7 rows). Keyset costs O(log N + n) with a total, unique, immutable sort key (a tiebreaker like `id`) and a matching composite index; it gives no jump-to-page-N and no cheap total count. Wrap it in an opaque cursor with a version byte, query binding, checksum or HMAC; cap `page_size`.
</details>

### 12. Walk through the idempotency-key protocol, including the three duplicate cases.

<details><summary>Answer</summary>

The client creates one key per logical operation and reuses it on retries. The server computes a fingerprint and atomically inserts `(tenant, key) -> in_flight` (unique constraint). Duplicate with state `done` and same fingerprint: replay the stored response byte for byte; state `in_flight`: 409 with `Retry-After`; different fingerprint: 422. Store the response in the same transaction as the effect; expire keys after the retry horizon (24 h is common); scope by tenant. External effects need a downstream key or an outbox, plus a lease for keys stuck in flight after a crash.
</details>

### 13. What should an error model contain, and which status codes separate overload from rate limiting?

<details><summary>Answer</summary>

A machine-readable stable `code`, a human message not relied upon by code, field-level detail for validation, a correlation ID and a retryability signal; RFC 9457 problem+json is the standard shape. Never 200 with an error body, never stack traces. 429 means this client exceeded its limit; 503 means the service is overloaded or a dependency is down; both carry `Retry-After`. Distinguish "operation failed" from "outcome unknown" (timeout), which needs reconciliation.
</details>

### 14. How do ETags support both caching and concurrency control?

<details><summary>Answer</summary>

Caching: `If-None-Match` with a matching ETag returns 304 with no body. Concurrency: `If-Match` on PUT/PATCH/DELETE returns 412 if the stored version differs, which is `UPDATE ... WHERE version = $v` in HTTP form and prevents lost updates without locks; require it with 428 where lost updates matter. ETags must be consistent across instances, or caching silently fails.
</details>

### 15. Compare token bucket, leaky bucket and fixed window rate limiting; how does a multi-instance gateway change accuracy?

<details><summary>Answer</summary>

Token bucket (rate r, burst b): sustained r with bursts to b; the best default. Leaky bucket smooths output. Fixed window is cheap but allows 2x the limit around window edges. Sliding window is accurate but costlier. With several gateway instances using local buckets, global overshoot is bounded by about instances x burst; exact counting needs shared state (a network hop). Reject early and cheaply, before authentication and the database; fairness per tenant is the actual goal.
</details>

### 16. Define backward and forward compatibility, and give two non-obvious breaking changes.

<details><summary>Answer</summary>

Backward: new code reads old data. Forward: old code reads new data. Both are needed across the support window for clients you do not control. Non-obvious breaking changes: adding an enum value (exhaustive matches fail unless "unknown values must be tolerated" was documented from v1), changing a default sort order or pagination semantics, changing units or meaning of a field while keeping its name, tightening validation, making an always-present field sometimes absent, changing error codes that clients parse.
</details>

### 17. List the protobuf compatibility rules that matter most.

<details><summary>Answer</summary>

The field number is the wire identity: never reuse or change it; remove fields by `reserved` number and name; adding fields with new numbers is safe; proto3 enums are open; `int32` to `int64` is wire-compatible but truncates for old readers; `int32` to `sint32` is incompatible (zigzag); 19000-19999 are reserved by the implementation. Run a breaking-change detector (for example `buf breaking`) in CI.
</details>

### 18. Compare URL, header and date-pinned versioning, and state a practical policy.

<details><summary>Answer</summary>

URL path: visible and cacheable but big-bang and stale `v1` forever. Header or media type: clean URLs, harder to test, needs `Vary`. Date-pinned per account (Stripe style): small incremental changes with opt-in upgrades, at the cost of server-side compatibility shims; worthwhile only with a large external developer base. Policy: evolve additively; reserve major versions for incompatible redesigns; publish a deprecation window (6-12 months for public APIs), send `Sunset` headers, and measure per-version traffic by client so "who uses v1" is a query.
</details>

### 19. What are the features of a robust webhook design?

<details><summary>Answer</summary>

At-least-once delivery with event IDs for dedupe; retries with exponential backoff and jitter over a documented window, then disabling the endpoint; a short per-request timeout (5-10 s); HMAC signature over timestamp plus body, rejecting stale timestamps (about 5 minutes); no ordering guarantee (carry a sequence, fetch current state if order matters); per-endpoint isolation so a slow receiver cannot delay others; a delivery log and replay; SSRF protection against internal addresses and blind redirects.
</details>

### 20. Describe the strangler fig, branch by abstraction, parallel run and dark launch, and the rollback test for each step.

<details><summary>Answer</summary>

Strangler: a facade routes one capability at a time to the new implementation; delete the old path at zero traffic. Branch by abstraction: introduce an interface in trunk, build the new implementation behind it, switch by flag, then remove the old one. Parallel run: send the same request to both, return the old result, diff offline (promote at an agreed unexplained diff rate; zero diffs in 30,000 requests gives about 0.01% at 95%); writes need a sandbox. Dark launch: ship disabled or shadow-only. The rollback test for every step: "how do we go back in under 10 minutes, and what happens to data written meanwhile?" Avoid dual writes; prefer CDC or single ownership.
</details>

### 21. What are the pitfalls of an API gateway, a mesh and a BFF?

<details><summary>Answer</summary>

Gateway: edge concerns only (TLS, authentication, rate limiting, routing); business logic in it creates a monolith in front of the services and a bottleneck; it is a single point of failure that must be redundant and sized for total traffic. Mesh: per-pod CPU and memory, extra latency per hop (traversed twice per call), a control plane to run, two-layer debugging, and retries that multiply with the application's; justified with dozens of services, polyglot stacks or a hard mTLS requirement. BFF: one per client type owned by that client's team; costs duplication, mitigated by pushing shared logic down.
</details>

### 22. What are fitness functions and give three examples for this module.

<details><summary>Answer</summary>

Automated checks of architectural properties that fail the build or an alert: "module `billing` imports nothing from `orders` internals", "no database role can read another module's schema" (a SQL check), "p99 of `GET /orders` under 120 ms at 500 rps" (a load test), "no synchronous chain deeper than 3 hops" (trace analysis), "cost per 1,000 requests under X". They keep an architecture from decaying in a 3-year-old codebase with many contributors.
</details>

## Part 2. Interview-style prompts

Time-box each to 35-45 minutes. Ask clarifying questions first (team size, traffic, consistency needs, change rate), state assumptions with numbers, and finish with what you would measure to know you were wrong. The same rubric below scores all four.

### Prompt 1. "We are a 15-person startup with a monolith that is slowing us down. Should we move to microservices?"

<details><summary>What a strong answer covers</summary>

Diagnose before prescribing: is the pain deploy contention, build time, scaling hot spots, or unclear ownership? Measure co-change history and deploy queue time. Options in order of cost: tighten modules inside the monolith (schemas, roles, interface-only calls, fitness functions), extract one or two slices with a strangler facade (notifications, catalog) on evidence, full microservices only when team and scale justify the platform overhead. Price the boundary: serial availability, hop latency, tail amplification, consistency (sagas, outbox), operational cost (CI/CD, tracing, on-call). Define success metrics (deploy frequency, lead time, change failure rate, p99, cost) and a stop condition. Rollback and incremental path stated. Names the distributed monolith risk and the shared-database trap.
</details>

### Prompt 2. "Design the public API for a payments service (create payment, refund, list payments, webhooks)."

<details><summary>What a strong answer covers</summary>

Resource model (`/payments`, `/payments/{id}/refunds`), opaque prefixed IDs, money in minor units plus currency. Idempotency keys (required on POST, fingerprint, replay, 409 in flight, 422 reuse, expiry 24 h, tenant scope, downstream key). Errors: problem+json with stable codes, retryability signal, outcome-unknown handling. Pagination: cursor on `(created_at, id)`, page-size cap. Rate limits and quotas: token bucket, 429 with `Retry-After`, per-tenant fairness. Versioning and deprecation policy (additive evolution, date-pinned or URL), `Sunset`. Webhooks: at-least-once, signature with timestamp, backoff with jitter, per-endpoint isolation, replay tool. Conditional requests (ETag, `If-Match`), long-running operations (202 and operation resource) for async methods. Security (authn, scoped keys, SSRF) and observability. Tests: contract suite and compatibility diff in CI.
</details>

### Prompt 3. "Our checkout split into services last year. Since then incidents cascade and p99 doubled. What do you do?"

<details><summary>What a strong answer covers</summary>

Hypotheses with evidence to collect: synchronous chain depth and fan-out from traces; retry layers and budgets; missing timeouts and bulkheads; shared database or common library; chatty calls (N+1 across services); cross-AZ cost and latency; deploy coupling. Quantify: serial availability product, hop count times added latency, tail amplification 1 - 0.99^n, retry multiplier (1 + r)^d. Mitigate first (deadlines, one retry layer with a 10% budget, bulkheads, breakers, shedding with 503 and `Retry-After`), then re-cut: merge services that always change together, batch endpoints, local read models via events with outbox, async confirmation where the user need not wait. Verify with load and fault injection (`sdm load http`, `sdm proxy`), set fitness functions, and describe how you would prove it improved.
</details>

### Prompt 4. "Plan the migration of a 12-year-old monolith's billing module to its own service with no downtime."

<details><summary>What a strong answer covers</summary>

Seam first (port or branch by abstraction) with the contract suite as the safety net; ownership of billing data decided (the new service owns it, the old code calls it, no dual writes); data migration by expand/backfill/verify (row counts and checksums), CDC during coexistence; strangler facade with shadow, then 1%, 10%, 100% by tenant or route, with an instantly tested rollback and a plan for data written meanwhile; idempotency keys across both paths so retries do not double charge; reconciliation queries; timeouts, breaker, bulkhead around the new hop; observability (request IDs, per-path metrics, diff rate); schedule and kill criteria; last-10% risks; deleting the old code. States what would make you stop.
</details>

### Scoring rubric (apply to each prompt, 20 points)

| Criterion | 0-1 (weak) | 2-3 (adequate) | 4-5 (strong) | Points |
|---|---|---|---|---|
| Clarifies forces and quantifies | declares a style or API immediately | asks about scale or team | states assumptions and derives numbers (availability product, hop latency, retry multiplier, load, cost) | 5 |
| Boundaries and data | draws boxes | names services and data stores | ownership per datum, IDs-only references, consistency story for each split transaction, co-change evidence | 5 |
| API and failure semantics | endpoints only | adds errors and pagination | idempotency, deadlines, retries with budget, overload contract (429 vs 503), compatibility and versioning policy | 5 |
| Evolution and proof | "we will refactor later" | phases listed | incremental path with rollback test, fitness functions, metrics that would show the decision was wrong | 5 |

Scores: 16-20 staff-level, 12-15 senior, 8-11 mid-level (revisit sections 2, 4, 6 and 10), under 8 redo the labs for the weak areas. Deduct 2 points each for: microservices proposed before asking about team size and domain clarity, no answer to "what if step 3 fails after step 2 succeeded?", dual writes, offset pagination on large mutable data, a 200 response with an error body, or "we will use a queue" without discussing ordering, duplicates, poison messages and lag.
