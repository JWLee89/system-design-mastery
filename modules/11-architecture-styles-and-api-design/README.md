# Module 11: Architecture styles and API design

An architecture style is a decision about where to put the boundaries, and a boundary is a place where you
pay. Inside a boundary a call costs nanoseconds, shares a transaction, and fails together with its caller.
Across a boundary a call costs hundreds of microseconds at best, can time out, can be retried, can arrive
twice, and can be answered by a different version of the code than the one you tested against. Every style in
this module (monolith, modular monolith, microservices, serverless, event-driven, cells) is a different answer
to "how many boundaries, where, and who owns each side". The API is what you promise across a boundary, and it
is the one part of a system that is expensive to change after the first external consumer exists.

Companion files (written alongside this lesson): `labs.md` (hands-on labs), `project.md` (the same product built
twice behind one HTTP contract), `drills.md` (estimation and reasoning drills), `review.md` (self-check and
interview prompts).

Prerequisites: module 01 (HTTP, TCP, timeouts), module 02 (queueing, tail latency, load testing), module 03
(data modeling) and module 05 (replication, consistency). This module leans on all four.

## 1. Why it matters, and what goes wrong without it

Most architecture failures are not technical failures. They are boundary failures:

* **The distributed monolith.** A team splits a monolith into 14 services in nine months, keeps one shared
  database, and deploys them together because they cannot be deployed independently. They now have the
  operational cost of microservices (14 pipelines, 14 dashboards, network failures, version skew) and the
  coupling of a monolith (one schema, lockstep releases). It is strictly worse than what they started with.
* **The big-bang rewrite.** A team rebuilds the system from scratch "properly". Eighteen months later the old
  system has moved on, the new one lacks 30% of the behaviour nobody wrote down, and the migration is never
  finished. The cure (strangler fig, parallel run) is in section 10.
* **The API that cannot change.** A public endpoint returns a field as an integer, 40 clients depend on it, a
  new requirement needs a string. Every change is now a negotiation, and some of the clients are in
  organizations you cannot contact. Hyrum's law: with enough consumers, every observable behaviour of your
  API is depended on by somebody, including the order of fields and the text of error messages.
* **Offset pagination at 20 million rows.** `GET /orders?page=400000&size=50` works in testing (1,000 rows)
  and takes seconds in production, because the database walks and discards 20 million index entries before
  returning 50. The same endpoint also returns duplicates and skips rows when anything is inserted between
  page fetches. Both bugs are in the contract, not the implementation, so fixing them is a breaking change.
* **The double charge.** A client times out on `POST /payments`, retries, and the server (which had in fact
  succeeded) charges twice. Retries are mandatory in a network; therefore every non-idempotent write needs a
  deduplication mechanism, and that mechanism is part of the API.
* **The retry storm.** Service A calls B calls C, each with 3 attempts. When C slows down, one user request
  becomes 3x3 = 9 requests to C, and C, already degraded, receives 9x the load. Without budgets, the
  architecture amplifies failure.

The staff-level skill is not knowing the vocabulary. It is being able to say: "Here are the three places we
could draw the boundary. Here is what each costs in latency, availability, consistency and team coordination,
with numbers. Here is the one we pick, here is the cheapest way to reverse it, and here is the metric that will
tell us we were wrong."

## 2. Mental model: the price list of a boundary

Write down what changes when a call crosses each kind of boundary. All latency numbers are approximate and
hardware-dependent; lab 3 has you measure them on your machine.

| Property | In-process call | Cross-process, same host (loopback) | Cross-host, same AZ | Cross-region |
|---|---|---|---|---|
| Latency (typical) | 1-100 ns | 50-200 us | 0.3-1.5 ms | 20-150 ms |
| Failure modes | panic only | + connection refused, timeout | + packet loss, partial failure, slow | + partition, asymmetric routes |
| Atomicity with caller | shared transaction | none | none | none |
| Version skew | impossible (one binary) | possible during deploy | possible | likely |
| Serialization | none | required | required | required |
| Debuggability | stack trace | logs + trace | distributed trace | distributed trace |
| Cost | free | CPU | CPU + cross-AZ traffic (about $0.01/GB each direction on AWS, approximate) | + egress |

The "fallacies of distributed computing" (Deutsch, Gosling and others, 1990s) are the checklist of what people
assume about the middle columns and shouldn't: the network is reliable, latency is zero, bandwidth is
infinite, the network is secure, topology doesn't change, there is one administrator, transport cost is zero,
the network is homogeneous.

Three formulas you will use constantly in this module:

1. **Serial availability.** A request that needs services with availabilities `a1..an` all up succeeds with
   probability `a1 * a2 * ... * an`. Five dependencies at 99.9% each give 0.999^5 = 99.5%, which is 3.6 hours
   of downtime per month instead of 43 minutes. Each synchronous dependency you add spends availability.
2. **Tail amplification** (Dean and Barroso, "The Tail at Scale", CACM 2013). If a request fans out to `n`
   backends and each is slow (above its own p99) with probability 0.01, the request is slow with probability
   `1 - 0.99^n`. At n = 10 that is 9.6%; at n = 100, 63%. Splitting one call into a fan-out of many small
   calls converts your backends' p99 into your p50.
3. **Retry amplification.** With `r` retries per layer and `d` layers, a failing leaf receives up to `(1+r)^d`
   attempts per user request. Three layers, two retries each: 27x. Mitigations: retry only at one layer, use
   retry budgets (retries limited to about 10% of requests), use deadlines propagated downward, and jitter.

Adding a hop also adds queueing. For an M/M/1 server with service time `s` and utilization `rho`, mean wait is
`rho/(1-rho) * s`. A new service running at 80% utilization adds 4x its service time in queue on average, and
far more at p99. Use `sdm sim queue --arrival-rate L --service-rate MU --servers C` (module 02) to see the
hockey stick before you commit to a topology.

```mermaid
flowchart LR
  subgraph Cheap["Cheap to change, cheap to call"]
    A["function / module<br/>(in-process)"]
  end
  subgraph Mid["Moderate"]
    B["service owned by your team<br/>(you deploy both sides)"]
  end
  subgraph Expensive["Expensive to change"]
    C["API consumed by other teams"]
    D["public API / webhooks / data formats"]
  end
  A --> B --> C --> D
```

The rightward direction costs more to change per unit of design mistake. Architecture is the discipline of
putting the expensive-to-change boundaries where the domain is stable and keeping the volatile parts inside
cheap boundaries.

## 3. The styles, and what each actually is

### 3.1 Monolith

One deployable artifact, one process image, usually one database. Calls are function calls, a request can use
one ACID transaction across everything, refactors are compile-checked, and local development is "run one
binary".

Strengths: lowest latency, simplest consistency, simplest operations (one pipeline, one dashboard, one thing to
page on), cheapest to run at small scale, and trivially debuggable. Weaknesses: build and test time grow with
size; one team's bad deploy takes everyone down; one hot code path forces you to scale the whole thing; a
shared codebase without enforced module boundaries decays into a "big ball of mud" where every package imports
every other. The weakness is real but it is a weakness of discipline, not of deployment topology: that is
the point of the modular monolith.

Scale reality check (approximate, measure your own): a well-written monolith on one 16-core machine with a
properly indexed Postgres behind it serves on the order of 2,000-10,000 simple read requests per second. Many
products with tens of millions of users have lived on a monolith plus read replicas. Shopify has publicly
described running a very large modular Rails monolith ("Deconstructing the Monolith", Shopify Engineering,
2019).

### 3.2 Modular monolith

One deployable, but the code is divided into modules with enforced boundaries: each module has a public
interface (functions or an in-process "API"), private internals, and, crucially, **private tables**. No module
reads another module's tables; it calls the owning module. Enforcement is by tooling (package visibility,
separate crates or build targets, dependency lint in CI, a schema-per-module convention with separate DB roles
that cannot select across schemas).

This is the default recommendation for a new product, for three reasons. (1) You do not yet know where the
domain boundaries are; moving a module boundary in one codebase is a refactor, moving a service boundary is a
migration. (2) You keep one transaction and one deploy while the team is small. (3) A well-modularized monolith
is the precondition for extracting a service later: the seam already exists, the data is already partitioned,
and the extracted module's callers already go through an interface. Fowler's "MonolithFirst" (2015) makes the
same argument: almost all successful microservice systems started as a monolith that grew too big, and almost
all systems built as microservices from scratch ran into serious trouble.

### 3.3 Microservices

Independently deployable services, each owning its data, communicating over the network, organized around
business capabilities, each owned by a single team. The defining property is **independent deployability**:
you can ship service X without coordinating with anyone, and X keeps working when its dependencies are down or
at a different version. If that is false, you have a distributed monolith (section 4.4).

What you buy: independent scaling and deployment, fault isolation (when done with timeouts, bulkheads and
fallbacks), team autonomy, technology heterogeneity where justified. What you pay:

* **Operational.** Per-service pipelines, deploy, config, secrets, dashboards, alerts, on-call; service
  discovery; distributed tracing (without which debugging is guesswork); versioned contracts; a platform team.
  A rough rule from practice (approximate and contested): below roughly 20-30 engineers, the platform overhead
  often exceeds the autonomy benefit.
* **Consistency.** No cross-service ACID. You get sagas (Garcia-Molina and Salem, "Sagas", 1987) with
  compensations, the outbox pattern for reliable event publication, idempotent consumers, and eventual
  consistency that product and support teams must understand.
* **Latency.** Each hop adds 0.3-1.5 ms RTT plus (de)serialization plus queueing. A request that touches 8
  services serially has 8 chances to be slow.
* **Availability.** Serial availability multiplies (section 2).
* **Org structure.** Conway's law (Melvin Conway, "How Do Committees Invent?", 1968): a system's design mirrors
  the communication structure of the organization that builds it. The Inverse Conway Maneuver is to design the
  teams you want and let the architecture follow. If three services are owned by one team, you will not get
  three independent services; you will get one system with three repos.

### 3.4 SOA

Service-oriented architecture (2000s) shares the idea of services but typically implies a central integration
layer (an enterprise service bus), shared canonical data models, coarse-grained services, SOAP/WS-* and
orchestration in the middle. Microservices are often described as "SOA done with smart endpoints and dumb
pipes" (Lewis and Fowler, "Microservices", 2014): the ESB's logic is pushed to the endpoints, data models are
per-service, and there is no central bus that every team must change. The failure mode of SOA was the
integration layer becoming the new monolith and the bottleneck for every team.

### 3.5 Serverless (functions as a service plus managed services)

You deploy functions; the platform provisions, scales (to zero and up) and bills per invocation and duration.
Strengths: no capacity planning for spiky or low-volume workloads, no idle cost, fast to start. Costs, with
the AWS Lambda model as the example (certain of the shape, numbers approximate): cold starts of roughly 100 ms
to over a second depending on runtime and package size; a maximum execution time (15 minutes on Lambda);
per-region concurrency limits that act as a hard ceiling; no persistent in-process state or long-lived
connections, which is why a function fleet can exhaust a relational database's connection limit (each
concurrent invocation may hold a connection, so you need a proxy or pooler such as pgbouncer or RDS Proxy);
vendor-specific event shapes; and a cost curve that crosses over. At sustained high utilization, provisioned
compute is typically several times cheaper per request than per-invocation billing. Rule: serverless wins on
spiky, low-average, glue and event-handler workloads; it loses on steady, high-throughput, latency-critical,
or stateful workloads. Amazon's Prime Video team published (2023) that moving one video-quality monitoring
component from a distributed serverless design to a single-process design cut its infrastructure cost by
about 90%; the lesson is not "serverless is bad" but "per-invocation billing plus per-hop state transfer is
expensive for a chatty pipeline".

### 3.6 Event-driven architecture

Components communicate by publishing and consuming events through a broker (Kafka-compatible log, queue, pub/sub).
Three distinct patterns hide under the name, and conflating them causes most of the confusion:

1. **Event notification.** "Order 17 was placed." Small event, consumers call back for details. Low coupling,
   but the control flow is invisible, and consumers calling back reintroduce synchronous coupling.
2. **Event-carried state transfer.** The event contains the data consumers need, so they maintain local read
   models and never call the producer. Maximizes availability and decoupling; costs duplicated data and
   eventual consistency.
3. **Event sourcing.** The events are the source of truth; current state is a fold over the log. Gives a full
   audit trail and time travel, costs schema evolution of an immutable history, snapshots, and a hard learning
   curve. Use for domains where history is the product (ledgers, bookkeeping), not by default.

Costs: at-least-once delivery means every consumer must be idempotent; ordering is guaranteed only per
partition, so choose the partition key by the entity whose order matters; debugging a business flow means
reconstructing it from several logs; poison messages need a dead-letter queue and an operational procedure;
and schema evolution of events is a public-API problem (section 7) because you rarely know all your consumers.
The consistency price: the producer must commit state and publish the event atomically, which is the
**transactional outbox** (write the event to an outbox table in the same transaction as the state change; a
relay publishes it, giving at-least-once publication). Dual writes (commit then publish) lose events on crash.

### 3.7 CQRS

Command Query Responsibility Segregation: separate the model that handles writes from the model that serves
reads, because their shapes and loads differ. In its mildest form it is two sets of classes over one database
(commands go through domain logic, queries bypass it with SQL projections). In its strong form there is a
separate read store (a denormalized table, a search index, a cache) fed by events from the write side. The
price of the strong form is read-your-writes: after a command succeeds, the read model lags by the propagation
delay (typically tens of ms to seconds). Mitigations: return the written resource in the command response,
route the writer's next reads to the primary for a few seconds, or have the client carry a version/LSN token
and wait for the read model to reach it. Use CQRS when read and write shapes truly diverge (a normalized write
model and a heavily joined dashboard) or when read scale dwarfs write scale; do not use it for CRUD.

### 3.8 Layered, hexagonal, clean (internal structure)

These are about the inside of one deployable, and they apply equally to a monolith or a microservice.

* **Layered** (presentation, business, persistence): dependencies point downward. Simple, but the domain
  depends on persistence, so tests need a database, and the business layer gets contorted by the schema.
* **Hexagonal / ports and adapters** (Cockburn, 2005) and **clean architecture** (Martin, 2017) invert it: the
  domain and application logic sit in the center and depend on nothing; they define **ports** (traits) for
  what they need (a repository, a payment gateway) and expose use cases; **adapters** (Postgres, HTTP handler,
  Kafka consumer, fake) implement those ports at the edge. The dependency rule: source-code dependencies point
  only inward.

```mermaid
flowchart LR
  HTTP["HTTP adapter<br/>(inbound)"] --> APP
  CLI["CLI / consumer adapter<br/>(inbound)"] --> APP
  subgraph Core["Domain + application core"]
    APP["use cases<br/>Checkout::pay"] --> DOM["domain model<br/>Order"]
    APP -. "port: OrderRepo" .-> P1(( ))
    APP -. "port: PaymentGateway" .-> P2(( ))
  end
  P1 --> PG["Postgres adapter"]
  P1 --> MEM["in-memory adapter (tests)"]
  P2 --> STRIPE["PSP HTTP adapter"]
  P2 --> FAKE["fake gateway (tests)"]
```

Why this matters for architecture and not only for tidiness: the port is exactly the seam you cut along to
extract a service. If `OrderRepo` is a trait today, tomorrow a `RemoteOrderRepo` adapter that calls an HTTP API
replaces the Postgres adapter and nothing in the core changes. It also makes the network boundary testable: you
can wrap any adapter in a latency/failure-injecting decorator. Cost: indirection, more types, and a temptation
to build ports for things that will never be swapped. Heuristic: define a port at every boundary that does I/O
or is owned by another team; do not define one for pure computation.

Rust sketch (compiles with `rustc --edition 2024`; the application service depends only on traits):

```rust
use std::collections::HashMap;
use std::sync::Mutex;

// Domain
#[derive(Debug, Clone, PartialEq)]
struct Order { id: u64, total_cents: u64, paid: bool }

#[derive(Debug, PartialEq)]
enum PayError { Declined, Unavailable }

// Outbound ports (owned by the domain, implemented by adapters)
trait OrderRepo { fn get(&self, id: u64) -> Option<Order>; fn save(&self, o: Order); }
trait PaymentGateway { fn charge(&self, order_id: u64, cents: u64) -> Result<(), PayError>; }

// Application service: depends only on ports
struct Checkout<R: OrderRepo, P: PaymentGateway> { repo: R, pay: P }

impl<R: OrderRepo, P: PaymentGateway> Checkout<R, P> {
    fn pay(&self, id: u64) -> Result<Order, String> {
        let mut o = self.repo.get(id).ok_or("not found")?;
        if o.paid { return Ok(o); } // idempotent
        self.pay.charge(o.id, o.total_cents).map_err(|e| format!("{e:?}"))?;
        o.paid = true;
        self.repo.save(o.clone());
        Ok(o)
    }
}

// Adapters
#[derive(Default)]
struct MemRepo(Mutex<HashMap<u64, Order>>);
impl OrderRepo for MemRepo {
    fn get(&self, id: u64) -> Option<Order> { self.0.lock().unwrap().get(&id).cloned() }
    fn save(&self, o: Order) { self.0.lock().unwrap().insert(o.id, o); }
}
struct FakeGateway { fail: bool }
impl PaymentGateway for FakeGateway {
    fn charge(&self, _: u64, _: u64) -> Result<(), PayError> {
        if self.fail { Err(PayError::Unavailable) } else { Ok(()) }
    }
}

fn main() {
    let repo = MemRepo::default();
    repo.save(Order { id: 1, total_cents: 500, paid: false });
    let svc = Checkout { repo, pay: FakeGateway { fail: false } };
    println!("{:?}", svc.pay(1));      // Ok(... paid: true)
    println!("{:?}", svc.pay(1));      // same result, no second charge
    println!("{:?}", svc.pay(2));      // Err("not found")
    let down = Checkout { repo: MemRepo::default(), pay: FakeGateway { fail: true } };
    down.repo.save(Order { id: 3, total_cents: 1, paid: false });
    println!("{:?}", down.pay(3));     // Err("Unavailable"): gateway down, order stays unpaid
}
```

Note what the sketch still gets wrong, deliberately: `charge` then `save` is not atomic. If the process dies
between them, the customer is charged and the order is unpaid. A real adapter passes an idempotency key to the
gateway (section 6.3) so the retry is safe. The architecture does not remove the distributed-systems problem;
it tells you where it lives.

### 3.9 Strangler fig, BFF, mesh, cells (structural patterns)

These are covered in sections 8 and 10; one-line definitions here so the comparison table is complete.

* **Strangler fig** (Fowler, 2004): grow a new system around the edges of the old one, routing one capability at
  a time to the new implementation behind a facade, until the old one can be deleted.
* **Backend for Frontend (BFF)** (Sam Newman): one purpose-built API layer per client type (web, mobile,
  partner) that aggregates and reshapes backend calls, so that backends are not bent to every client.
* **Service mesh and sidecars**: a proxy (Envoy, Linkerd's proxy) deployed beside each service instance handles
  mTLS, retries, timeouts, load balancing and telemetry uniformly, controlled by a control plane (Istio,
  Linkerd).
* **Cell-based architecture**: partition the entire stack (not only the database) into N independent,
  identical "cells", each serving a fixed subset of tenants; a thin router maps tenant to cell. A failure,
  bad deploy or noisy tenant hurts one cell, not everyone. The blast radius is 1/N. AWS documents this in its
  Well-Architected material and Builders' Library (including shuffle sharding).

### 3.10 Comparison table

| Style | Wins when | Loses when | Consistency | Ops cost | Team shape |
|---|---|---|---|---|---|
| Monolith | < ~20 engineers, domain unclear, speed of change | build times explode, many teams colliding | ACID everywhere | lowest | one team or loosely coupled |
| Modular monolith | 10-100 engineers, want seams without network | one module needs different scaling/runtime/availability | ACID, enforced module ownership | low | module owners |
| Microservices | many teams need independent release and scaling; clear stable boundaries | small team; unclear domain; chatty domain | eventual across services; sagas | high (platform needed) | stream-aligned teams per service |
| SOA/ESB | legacy integration with heterogeneous enterprise systems | greenfield | mixed | high, central bottleneck | central integration team (the problem) |
| Serverless | spiky/low volume, glue, event handlers | steady high QPS, strict latency, long jobs, connection-heavy DB use | per-service | low ops, high cost at scale | small teams |
| Event-driven | fan-out to many consumers, decoupled in time, audit | need immediate read-your-writes, simple CRUD | eventual | medium-high (broker, DLQ, schemas) | producers must treat events as public API |
| CQRS | read/write shapes or loads differ greatly | CRUD | eventual read model | medium | - |
| Cell-based | large multi-tenant, blast-radius requirement | small scale (N cells multiplies fixed cost) | per cell | high (N stacks, router, cell migration) | platform team |

Decision procedure (use it in the project's ADR): start from the **forces**, not the style. Write the
quantified requirements (team count, deploy frequency desired, scaling asymmetry between components,
availability target per component, data consistency needs between them), then ask which boundaries the forces
justify. A boundary needs a justification such as "component X needs 20x the instances of the rest",
"component Y has an availability target of 99.99% while the rest has 99.9%", "team Z must release hourly and
the rest release weekly", or "a regulatory boundary requires separate data". "It's cleaner" is not a
justification.

## 4. Service boundaries: where to cut

### 4.1 Coupling and cohesion

Parnas ("On the Criteria To Be Used in Decomposing Systems into Modules", 1972) gave the foundational advice:
decompose by what is likely to change (information hiding), not by processing steps. Constantine and Yourdon
(Structured Design, 1979) gave the vocabulary: you want **high cohesion** inside a module (things that change
together live together) and **low coupling** between modules (a change in one rarely forces a change in
another). Quantify it:

* **Instability** `I = Ce / (Ca + Ce)` (Robert Martin), where `Ce` is efferent coupling (modules this one
  depends on) and `Ca` is afferent (modules depending on it). `I` near 0 means many depend on it and it
  depends on few: it must be stable, change slowly, and be abstract. `I` near 1 is a leaf that is free to
  change. Dependencies should point toward stability.
* **Connascence** (Meilir Page-Jones): a taxonomy of coupling strength. From weak to strong: name, type,
  meaning (magic values), position (argument order), algorithm (both sides must implement the same hashing),
  execution order, timing, value, identity. Across a service boundary you want only name, type and, at worst,
  meaning. Connascence of timing or execution order across services is a distributed-monolith symptom.
* **Change coupling from history**: `git log` co-change analysis. If two supposedly separate modules change in
  the same commit more than ~30% of the time, the boundary is in the wrong place. This is the most honest
  empirical test of a boundary you have, and the module 11 lab 1 uses it.

### 4.2 Domain-driven design as a boundary-finding tool

Evans (Domain-Driven Design, 2003) gives three concepts that map directly to architecture.

* **Bounded context**: a boundary within which a model and its language are consistent. "Customer" in billing
  (a legal entity with a tax ID and payment terms) is not "customer" in support (a person with tickets and a
  satisfaction score). Forcing one `Customer` model across both produces a god-object with 90 columns that
  every team is afraid to touch. A bounded context is the best default candidate for a service or module,
  because within it the language is unambiguous and between contexts you translate explicitly.
* **Aggregate**: a cluster of entities treated as a unit for consistency, with one root; invariants are
  enforced inside an aggregate within one transaction. Rule (Vernon, Implementing Domain-Driven Design, 2013):
  keep aggregates small, reference other aggregates by identity, and update one aggregate per transaction.
  The aggregate is the unit that must never span a network boundary; cutting through an aggregate forces a
  distributed transaction for what was a local invariant.
* **Context map**: the relationships between contexts (shared kernel, customer/supplier, conformist,
  anti-corruption layer, open host service with published language). An **anti-corruption layer** translates a
  foreign model to yours so its quirks do not leak in; it is the adapter in the hexagon.

Heuristics for a good cut: (1) the boundary matches an aggregate or group of aggregates, never splits one;
(2) calls across it are infrequent and coarse-grained ("place order", not "get field X of Y"); (3) the two
sides can tolerate each other being down for a bounded time; (4) one team can own each side; (5) the data on
each side has a clear single writer.

### 4.3 Data ownership and the shared database

**Each piece of data has exactly one owning module/service; the owner is the only writer and the only direct
reader.** Others get it through the owner's API or through events that populate their own read copy.

The shared-database integration pattern is the most common anti-pattern in practice because it is the fastest
way to share data. Its costs: (1) the schema is now a public API with no versioning or consumer
inventory, so column renames and type changes are impossible without coordinated releases; (2) any consumer can
take locks or run an expensive query that harms the owner's latency; (3) invariants are enforced by every
writer independently, and will drift; (4) you cannot move the data or change the engine. Sam Newman's rule:
the database is an implementation detail of the service.

Practical enforcement in a modular monolith: one Postgres schema per module (`orders.*`, `billing.*`), one
database role per module with grants only on its own schema, and a CI check that fails if a module's SQL
references another's schema. Cross-module reads go through the module's interface or a view that is
deliberately published and versioned.

Data referenced across contexts is stored by ID only, with no foreign key constraint across the boundary
(you cannot enforce it after extraction). You trade referential integrity for independence and add a
reconciliation job to detect dangling references.

```mermaid
erDiagram
  ORDERS_ORDER ||--|{ ORDERS_LINE : contains
  ORDERS_ORDER }o..|| CATALOG_PRODUCT : "product_id (by ID, no FK)"
  ORDERS_ORDER }o..|| IDENTITY_USER : "user_id (by ID, no FK)"
  BILLING_INVOICE }o..|| ORDERS_ORDER : "order_id (by ID, no FK)"
  ORDERS_ORDER {
    bigint id PK
    bigint user_id
    text status
    bigint total_cents
    timestamptz created_at
  }
  ORDERS_LINE {
    bigint order_id PK
    int line_no PK
    bigint product_id
    int quantity
    bigint unit_price_cents "snapshot, not a join to catalog"
  }
  BILLING_INVOICE {
    bigint id PK
    bigint order_id
    text state
  }
  CATALOG_PRODUCT { bigint id PK }
  IDENTITY_USER { bigint id PK }
```

Note `unit_price_cents` copied into the order line: the order context stores a **snapshot** of what it needs
from the catalog at the time of the order. That is both correct (the price at purchase must not change when
the catalog changes) and decoupling.

### 4.4 Distributed monolith: diagnosis

You have one if most of these are true: services are deployed together or in a required order; changes
routinely span 3+ repos; services share a database or share a "common" library holding domain models; a
synchronous call chain of depth 4+ is on the critical path of the main user flow; one service's outage takes
down all the others; integration testing requires starting everything; and you cannot name the team that owns a
given table. Cure: usually *merge* services back (the unglamorous, correct answer), or finish the job by
giving each service its data and replacing synchronous chains with events or local read models.

## 5. Communication styles

### 5.1 Synchronous versus asynchronous

| | Synchronous request/response | Asynchronous messaging |
|---|---|---|
| Coupling in time | caller needs callee up now | producer does not need consumer up |
| Latency to the user | sum of the chain | only the producer's own work |
| Failure handling | timeout, retry, circuit breaker, fallback | queue absorbs; DLQ for poison; consumer lag as the signal |
| Consistency | can return the result immediately | eventual; user may need polling or push |
| Debugging | one trace | correlation IDs across a log of events |
| Backpressure | explicit (429, 503) | implicit (queue grows; must be monitored and bounded) |
| Choose when | the caller needs the answer to proceed (auth check, price quote) | the work can finish later or fan out (email, indexing, analytics, downstream projections) |

A queue does not remove overload; it moves it. If the arrival rate exceeds the consumption rate, the queue and
its latency grow without bound (module 02). An async design still needs a bound, a lag alert, and a decision on
what to shed.

Every synchronous call needs, at minimum: a **deadline** (an absolute time propagated downstream, so a callee
does not work on a request whose caller has given up), a bounded retry policy with jitter and only for
idempotent operations or those carrying idempotency keys, and a circuit breaker or concurrency limit so a slow
dependency cannot absorb all your threads (the bulkhead pattern; Nygard, Release It!). The timeout hierarchy
rule: a caller's timeout must exceed the callee's total time including its retries, else the caller retries a
request that is still running and doubles the load.

### 5.2 REST, gRPC, GraphQL

| | REST/JSON over HTTP | gRPC (HTTP/2 + protobuf) | GraphQL |
|---|---|---|---|
| Contract | OpenAPI (optional, by convention) | `.proto` (mandatory, code-generated) | schema (mandatory, introspectable) |
| Payload | JSON text, human-readable; roughly 2-5x larger than protobuf for typical records (approximate) | binary protobuf, compact | JSON, shaped by the client's query |
| Streaming | SSE, long-poll, WebSocket separately | unary, server, client, bidirectional streaming built in | subscriptions (separate transport) |
| Caching | HTTP caching, CDNs, ETags work natively | not cacheable by HTTP intermediaries (POST over HTTP/2) | hard: usually one POST endpoint; needs persisted queries |
| Evolvability | additive JSON fields; discipline needed | strong rules for field numbers; tooling detects breaks | add fields, deprecate; clients select, so unused fields are safe to remove after usage data |
| Browser/third-party | universal | needs gRPC-Web or proxy | works in browsers |
| Typical use | public APIs, simple CRUD, cache-friendly reads | internal service-to-service, polyglot, low latency, streaming | aggregation for many client shapes (mobile/web), BFF |
| Main hazard | over/under-fetching, inconsistent conventions | tight coupling to generated stubs, harder to debug by hand | N+1 resolvers, unbounded query cost, authorization per field, cache difficulty |

Mechanisms worth knowing: gRPC carries a deadline and cancellation per call and has a fixed set of 16 status
codes; the HTTP/2 multiplexing means one connection serves many concurrent calls, which is also why L4 load
balancers distribute poorly (all calls ride one long-lived connection to one backend; you need L7 or
client-side balancing). GraphQL defends itself with query depth limits, complexity/cost analysis, persisted
queries (allow-listed query hashes), and DataLoader-style batching to turn N+1 resolver fetches into one
batched fetch. Cost-based rate limiting (charge by estimated query cost, not by request count) is the only
rate limit that makes sense for GraphQL.

Selection rule of thumb: public and partner APIs default to REST/JSON (cacheable, debuggable with curl,
universal); internal east-west traffic with many calls defaults to gRPC if the team can operate it, otherwise
REST is fine at moderate scale; GraphQL earns its complexity when multiple client types with different data
needs sit in front of many backends, usually as a BFF. The protocol is rarely the bottleneck: a poorly chosen
boundary (chatty, fine-grained) costs more than the 2-5x payload difference.

## 6. API design in depth

The principle behind everything below: **an API is a contract with unknown future consumers; design for the
change you can't foresee.** Postel's law ("be liberal in what you accept") is dangerous at the contract level
because accepted garbage becomes depended-upon behaviour (Hyrum's law). Prefer the **tolerant reader** on the
consuming side (ignore unknown fields) and strict validation on the producing side.

### 6.1 Resource modeling

* Nouns, plural collection names, stable opaque IDs: `/orders`, `/orders/{id}`, `/orders/{id}/lines`. Nest at
  most one level; deeper nesting couples URLs to hierarchies that will change.
* Use verbs only for actions that don't fit CRUD, and model them as sub-resources or custom methods:
  `POST /orders/{id}:cancel` (Google AIP-136 style) or `POST /orders/{id}/cancellation`. Avoid `PUT
  /orders/{id}` with a `status` field if the transition has business rules; make the transition explicit.
* IDs: do not expose sequential database integers publicly (enumeration, and they leak volume). Use random or
  time-ordered opaque IDs (UUIDv7, ULID, or prefixed IDs like `ord_...`). Time-ordered IDs keep B-tree inserts
  mostly append-only (module 03/04), random v4 UUIDs cause index page splits and poor locality.
* Idempotence and safety by method (RFC 9110): GET, HEAD, OPTIONS are safe; PUT and DELETE are idempotent;
  POST is neither; PATCH is not guaranteed idempotent. A client may retry anything idempotent blindly; POST
  needs section 6.3.
* Money as integer minor units plus currency code, never floats. Timestamps in UTC ISO-8601 (RFC 3339).
  Enumerations as strings with an "unknown value" policy documented for clients.
* Representation: separate your wire model from your storage model. A column rename must never be an API
  change.

### 6.2 Pagination: offset versus keyset versus cursor

**Offset**: `LIMIT n OFFSET k`. The database must produce and discard the first `k` rows, so cost is
`O(k + n)`: page 1 is fast and page 400,000 is slow. With a covering index on the sort key and 20M rows, an
offset of 10M walks about 10M index entries (and, unless index-only, heap pages); expect seconds on typical
hardware (approximate; lab 4 measures it). Worse, it is **unstable under writes**: if `m` rows are inserted
before the current position between two page fetches, the next page repeats `m` rows; if deleted, it skips
`m`. Strengths: random access to page N, trivial to implement, a total count is natural. Use for small bounded
datasets and admin UIs where page numbers matter.

**Keyset (seek) pagination**: remember the sort key of the last row and ask for rows after it:

```sql
SELECT id, created_at, total_cents
FROM orders
WHERE (created_at, id) < ($1, $2)   -- row-value comparison, uses the index
ORDER BY created_at DESC, id DESC
LIMIT 51;                           -- page size + 1 to learn whether there is a next page
```

Cost is `O(log N + n)` regardless of depth: an index descent to the boundary and `n` sequential entries.
Requirements: a **total, unique, immutable** sort order (hence the `id` tiebreaker; without it, rows sharing a
`created_at` straddling a page boundary are skipped or repeated), and a matching composite index
`(created_at DESC, id DESC)` (or a plain index scanned backward). Weaknesses: no jump to page N; sorts by
arbitrary user-chosen columns need an index per sort order; nullable sort columns need care (`NULLS LAST`
semantics in the comparison); you cannot cheaply count. A frequent bug: mixed-direction ordering
(`created_at DESC, id ASC`) cannot use the row-value shortcut and needs an expanded boolean predicate
(`created_at < $1 OR (created_at = $1 AND id > $2)`).

**Cursor**: the API-level wrapper around keyset. The client receives an opaque `next_page_token` and sends it
back unchanged. Opaque means you may change what is inside (the sort keys, the index, the encoding) without a
breaking change; the contract is "pass back what you were given". Good cursors include a version byte (so old
tokens can be rejected cleanly or still decoded), the keyset values, a bound to the query (filter hash) so a
token from one query is not replayed on another, an expiry if the underlying data is retention-limited, and
an integrity check (checksum or HMAC) so tampering yields `400` and not a crafted SQL predicate. If sort keys
leak sensitive data (e.g. last row's email), encrypt rather than only sign. Google's AIP-158 documents this
page-token convention (`page_size`, `page_token`, `next_page_token`).

| | Offset | Keyset/cursor | Snapshot cursor (server-held) |
|---|---|---|---|
| Cost at depth | O(offset) | O(log N) | O(log N) |
| Stable under writes | no | yes (never duplicates; may miss rows inserted behind the cursor, which is usually correct) | yes, point-in-time |
| Jump to page N | yes | no | no |
| Total count | cheap-ish (still a scan) | expensive; provide approximate or omit | at snapshot |
| Server state | none | none | yes (memory, expiry, failover) |
| Choose | small/admin | default for feeds and lists | exports, reports needing exact consistency |

A page-size cap (say max 200) is part of the contract; without it a client requesting `page_size=10000000`
is a denial-of-service on yourself.

Rust cursor codec: version byte, big-endian keyset values, FNV-1a checksum, base64url (std only; FNV is an
integrity check against accidents, not security; use an HMAC for tamper resistance):

```rust
/// Opaque keyset cursor: (created_at_micros, id) plus a version byte and a checksum.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct Cursor { created_at_us: i64, id: u64 }

const V1: u8 = 1;
const ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn fnv1a(b: &[u8]) -> u32 {
    let mut h: u32 = 0x811c9dc5;
    for &x in b { h ^= x as u32; h = h.wrapping_mul(0x01000193); }
    h
}

fn b64url(data: &[u8]) -> String {
    let mut out = String::new();
    for ch in data.chunks(3) {
        let n = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32;
        for i in 0..=ch.len() { out.push(ALPHA[((n >> (18 - 6 * i)) & 63) as usize] as char); }
    }
    out
}

fn unb64url(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for ch in s.as_bytes().chunks(4) {
        if ch.len() == 1 { return None; }
        let mut n = 0u32;
        for (i, c) in ch.iter().enumerate() {
            let v = ALPHA.iter().position(|a| a == c)? as u32;
            n |= v << (18 - 6 * i);
        }
        for i in 0..ch.len() - 1 { out.push((n >> (16 - 8 * i)) as u8); }
    }
    Some(out)
}

impl Cursor {
    fn encode(&self) -> String {
        let mut b = Vec::with_capacity(21);
        b.push(V1);
        b.extend_from_slice(&self.created_at_us.to_be_bytes());
        b.extend_from_slice(&self.id.to_be_bytes());
        let c = fnv1a(&b);
        b.extend_from_slice(&c.to_be_bytes());
        b64url(&b)
    }
    fn decode(s: &str) -> Result<Cursor, &'static str> {
        let b = unb64url(s).ok_or("malformed")?;
        if b.len() != 21 { return Err("bad length"); }
        if b[0] != V1 { return Err("unsupported version"); }
        let sum = u32::from_be_bytes(b[17..21].try_into().unwrap());
        if fnv1a(&b[..17]) != sum { return Err("checksum"); }
        Ok(Cursor {
            created_at_us: i64::from_be_bytes(b[1..9].try_into().unwrap()),
            id: u64::from_be_bytes(b[9..17].try_into().unwrap()),
        })
    }
}

fn main() {
    let c = Cursor { created_at_us: 1_767_225_600_000_000, id: 19_999_999 };
    let t = c.encode();
    println!("{t} ({} chars)", t.len());          // 28 chars
    assert_eq!(Cursor::decode(&t), Ok(c));
    let mut bad = t.clone().into_bytes();
    bad[5] = if bad[5] == b'A' { b'B' } else { b'A' };
    println!("{:?}", Cursor::decode(std::str::from_utf8(&bad).unwrap())); // Err("checksum")
}
```

### 6.3 Idempotency keys

The problem: a client sends `POST /payments`, the connection drops before the response. The client cannot
distinguish "request never arrived" from "request succeeded, response lost". Retrying risks a duplicate;
not retrying risks a loss. The mechanism that resolves this is the **idempotency key**, popularized by Stripe
(`Idempotency-Key` request header; Stripe stores the first result for a key, including error responses, and
replays it, and prunes keys after 24 hours; an IETF draft proposes standardizing the header). Algorithm:

1. Client generates a unique key (UUID) **per logical operation** (not per attempt) and sends it on every
   retry of that operation.
2. Server computes a **fingerprint** of the request (method, path, canonical body hash).
3. Server atomically inserts `(tenant, key) -> {state: in_flight, fingerprint}` (a unique constraint makes
   this race-free). If the insert succeeds, execute. If the key exists:
   * state `done` and same fingerprint: **replay** the stored status and body byte for byte;
   * state `in_flight`: return `409 Conflict` (with `Retry-After`) because the first attempt is still running;
   * different fingerprint: return `422` (key reuse with a different request is a client bug).
4. On completion, store the response in the same transaction as the business effect (so "effect happened" and
   "result recorded" cannot diverge). If the effect is external (a PSP charge), pass a derived key
   downstream and design the recovery path: a key stuck `in_flight` after a crash needs a lease timeout and
   a reconciliation step.
5. Expire keys after a window that covers the client's maximum retry horizon (24 hours is common).

Scope keys by tenant/credential; otherwise one customer can replay or collide with another's. Store
**the response**, not just "seen", otherwise the retry cannot return the original result (an HTTP 201 with
the created ID). Natural idempotency is better when available: `PUT /resources/{client-chosen-id}` or a
unique business key (order number) with `INSERT ... ON CONFLICT DO NOTHING` needs no extra table.

```rust
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
struct Response { status: u16, body: String }

enum Slot { InFlight { fingerprint: u64 }, Done { fingerprint: u64, resp: Response } }

#[derive(Default)]
struct IdemStore(HashMap<String, Slot>);

enum Begin { Execute, Replay(Response), InProgress, Mismatch }

impl IdemStore {
    fn begin(&mut self, key: &str, fp: u64) -> Begin {
        match self.0.get(key) {
            None => { self.0.insert(key.into(), Slot::InFlight { fingerprint: fp }); Begin::Execute }
            Some(Slot::InFlight { fingerprint }) =>
                if *fingerprint == fp { Begin::InProgress } else { Begin::Mismatch },
            Some(Slot::Done { fingerprint, resp }) =>
                if *fingerprint == fp { Begin::Replay(resp.clone()) } else { Begin::Mismatch },
        }
    }
    fn finish(&mut self, key: &str, fp: u64, resp: Response) {
        self.0.insert(key.into(), Slot::Done { fingerprint: fp, resp });
    }
}

fn main() {
    let mut s = IdemStore::default();
    assert!(matches!(s.begin("k1", 11), Begin::Execute));
    assert!(matches!(s.begin("k1", 11), Begin::InProgress));   // concurrent retry: 409
    s.finish("k1", 11, Response { status: 201, body: "{\"id\":1}".into() });
    match s.begin("k1", 11) { Begin::Replay(r) => println!("replay {} {}", r.status, r.body), _ => unreachable!() }
    assert!(matches!(s.begin("k1", 99), Begin::Mismatch));     // same key, different body: 422
}
```

This single-threaded sketch hides the real difficulty: in a database the `begin` is one `INSERT` guarded by
a unique constraint, and `finish` must commit atomically with the business write. Lab 6 makes you implement it
against Postgres and prove it with a replay test harness: N concurrent duplicates must produce exactly one
effect.

### 6.4 Error models

Requirements: machine-readable, stable codes; human-readable message not relied on by code; enough structure
for field-level validation; an explicit retryability signal; a correlation ID. The standard is RFC 9457
"Problem Details for HTTP APIs" (`application/problem+json`, obsoleting RFC 7807): `type`, `title`, `status`,
`detail`, `instance` plus extension members. Pick the HTTP status for generic clients and a stable `code` in
the body for programs.

| Situation | Status | Retry? |
|---|---|---|
| Malformed/invalid input | 400 (or 422 for semantic validation; choose one and document) | no, fix request |
| Unauthenticated / unauthorized | 401 / 403 | no |
| Not found (also use 404 to hide existence for authorization) | 404 | no |
| State conflict (version mismatch, duplicate) | 409 / 412 | after re-reading |
| Rate limited | 429 + `Retry-After` (RFC 6585) | yes, after the wait |
| Server bug | 500 | only if idempotent |
| Overloaded / dependency down | 503 + `Retry-After` | yes, with backoff and jitter |
| Gateway upstream timeout | 504 | only if idempotent or keyed |

Rules: never leak stack traces or SQL; return the same shape for every error; do not use 200 with an error
body (breaks every intermediary, monitor and retry policy); distinguish "the operation failed" from "the
outcome is unknown" (timeout), because only the latter needs reconciliation. Add `retry_after_ms` or the
`Retry-After` header on shedding responses; the client side of load shedding is meaningless without it.

```rust
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Code { InvalidArgument, NotFound, Conflict, RateLimited, Unavailable, Internal }

impl Code {
    fn http_status(self) -> u16 {
        match self {
            Code::InvalidArgument => 400,
            Code::NotFound => 404,
            Code::Conflict => 409,
            Code::RateLimited => 429,
            Code::Unavailable => 503,
            Code::Internal => 500,
        }
    }
    /// Safe to retry without an idempotency key?
    fn retryable(self) -> bool { matches!(self, Code::RateLimited | Code::Unavailable) }
    fn as_str(self) -> &'static str {
        match self {
            Code::InvalidArgument => "invalid_argument",
            Code::NotFound => "not_found",
            Code::Conflict => "conflict",
            Code::RateLimited => "rate_limited",
            Code::Unavailable => "unavailable",
            Code::Internal => "internal",
        }
    }
}

#[derive(Debug)]
struct FieldViolation { field: String, reason: &'static str }

#[derive(Debug)]
struct ApiError {
    code: Code,
    message: String,
    violations: Vec<FieldViolation>,
    retry_after_ms: Option<u64>,
}

impl ApiError {
    fn new(code: Code, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), violations: vec![], retry_after_ms: None }
    }
    fn field(mut self, field: &str, reason: &'static str) -> Self {
        self.violations.push(FieldViolation { field: field.into(), reason });
        self
    }
    fn retry_after(mut self, ms: u64) -> Self { self.retry_after_ms = Some(ms); self }

    fn to_json(&self) -> String {
        let mut s = format!(r#"{{"error":{{"code":"{}","message":"{}""#, self.code.as_str(), esc(&self.message));
        if !self.violations.is_empty() {
            s.push_str(r#","violations":["#);
            for (i, v) in self.violations.iter().enumerate() {
                if i > 0 { s.push(','); }
                s.push_str(&format!(r#"{{"field":"{}","reason":"{}"}}"#, esc(&v.field), v.reason));
            }
            s.push(']');
        }
        if let Some(ms) = self.retry_after_ms { s.push_str(&format!(r#","retry_after_ms":{ms}"#)); }
        s.push_str("}}");
        s
    }
}

fn esc(s: &str) -> String { s.replace('\\', "\\\\").replace('"', "\\\"") }

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}): {}", self.code.as_str(), self.code.http_status(), self.message)
    }
}
impl std::error::Error for ApiError {}

fn main() {
    let e = ApiError::new(Code::InvalidArgument, "bad request").field("page_size", "must be <= 200");
    println!("{} retryable={}\n{}", e, e.code.retryable(), e.to_json());
    let e = ApiError::new(Code::RateLimited, "slow down").retry_after(250);
    println!("{}", e.to_json());
}
```

(The snippet emits dead-code warnings for unconstructed variants; that is expected in a sketch. The design
point is that the set of codes is a closed enum mapped once to HTTP, so no handler can invent a status.)

### 6.5 Filtering, sorting, partial responses

* **Filtering**: simple equality as query params (`?status=paid&country=KR`); ranges as `created_after` and
  `created_before` (explicit beats operator-encoding like `created[gte]` unless you need many operators).
  Only allow filters you have indexes for; an unindexed filter on a 20M-row table is a self-inflicted outage.
  Document the maximum number of IN values. Free-form query languages (`filter=` expressions as in Google
  AIP-160) are powerful but require a parser, a validator and cost limits.
* **Sorting**: allow a small whitelist; each allowed sort needs an index (see keyset).
* **Partial responses**: `fields=id,status,total` (field masks, Google's convention) or `expand=customer` to
  inline related resources (Stripe's `expand[]`). Costs: the server cannot cache one representation, every
  field combination is a contract surface, and field masks mean authorization must run per field. Benefit:
  mobile clients save bandwidth and avoid N+1 round trips. GraphQL is this idea taken to its limit.

### 6.6 Conditional requests and ETags

An `ETag` is a validator for a representation. Two uses:

1. **Caching (RFC 9111)**: client sends `If-None-Match: "v42"`; if unchanged the server returns `304 Not
   Modified` with no body, saving bandwidth and serialization (the server may still do the database read; to
   skip it, derive the ETag from a cheap `updated_at`/version column).
2. **Optimistic concurrency**: client sends `If-Match: "v42"` on `PUT/PATCH/DELETE`; if the stored version
   differs the server returns `412 Precondition Failed`. This prevents lost updates in read-modify-write
   cycles without server-side locks, the HTTP form of `UPDATE ... WHERE version = $v`. Require it
   (`428 Precondition Required`) on resources where lost updates matter.

Use strong ETags for byte-exact representations and weak ETags (`W/"..."`) for semantic equivalence.
Beware ETags that vary per load-balanced instance (e.g. derived from a timestamp of process start or gzip
variants), which silently defeat caching.

### 6.7 Rate limiting and quotas

Distinguish: a **rate limit** protects the system over short windows (requests per second, burst allowed); a
**quota** is a business allocation over long windows (100,000 calls per month per plan); **concurrency limits**
bound in-flight requests. Algorithms: token bucket (rate `r`, capacity `b`: allows bursts up to `b`, sustained
`r`; the best default), leaky bucket (smooths output), fixed window (cheap, but permits 2x burst at window
edges), sliding window log or counter (accurate, costlier). Dimensions: per API key, per tenant, per IP (weak:
NAT, IPv6), per endpoint class (write limits stricter than read), global. Return `429` with `Retry-After`; the
IETF draft "RateLimit header fields for HTTP" standardizes `RateLimit-Limit/Remaining/Reset` (draft status;
vendors use `X-RateLimit-*` today). In a multi-instance gateway, exact global counting costs a network hop to
shared state (Redis); the usual compromise is local buckets with periodic reconciliation, accepting a bounded
overshoot of about `instances * burst`. Fairness is the real goal: one noisy tenant must not consume another's
share (section 12.1). Reject early and cheaply, before authentication cost and before the database.

### 6.8 Long-running operations

If work exceeds a few seconds (or an unbounded time), do not hold the HTTP request. Pattern: `POST
/exports` returns `202 Accepted` with `Location: /operations/{id}`; `GET /operations/{id}` returns
`{state: pending|running|succeeded|failed|cancelled, progress, result_url, error}` and may include a
`Retry-After` polling hint; `DELETE`/`:cancel` cancels. Google's AIP-151 formalizes this as the
`Operation` resource. Make the create idempotent (section 6.3), persist the operation record before returning
(so a crash does not orphan it), and retain results for a documented period. For completion push, offer a
webhook plus polling as a fallback, because webhooks are unreliable by nature.

### 6.9 Webhooks

Webhooks are your API calling your customers' servers, so every assumption you make about your own services is
false. Design: **at-least-once** delivery (receivers must dedupe on the event ID you include); retries with
exponential backoff and jitter over a documented window (hours to days), then disable the endpoint and notify
the owner; a short per-request timeout (5-10 s) so slow receivers cannot pin your workers; **signatures**
(HMAC-SHA256 over timestamp plus body with a per-endpoint secret; Stripe's `Stripe-Signature` header with
timestamp is the reference design; reject timestamps older than ~5 minutes to block replays); no ordering
guarantee (include a sequence/timestamp, and tell receivers to fetch current state if order matters);
per-endpoint isolation (a slow receiver must not delay others; one queue or concurrency limit per endpoint);
a delivery log and replay tool for customers; and SSRF protection (never deliver to internal IP ranges or
follow redirects blindly).

### 6.10 Bulk APIs

N single calls amortize badly: connection setup, auth, round trips, and per-request overhead dominate. Bulk
endpoints (`POST /orders:batchCreate`) cut cost but introduce **partial failure**. Choose and document one of:
all-or-nothing (one transaction, `4xx` on any invalid item; simple, but one bad row blocks the batch);
per-item results (`207`-style or a `200` with an array of `{index, status, error}`; the client must handle
mixed outcomes and the batch needs a per-item idempotency scheme); or asynchronous (accept the batch as a
long-running operation and report per-item results). Cap batch size (for example 1,000 items or 5 MB) and
specify ordering. Bulk load in the lab with `sdm gen` output makes the cost difference concrete.

### 6.11 HATEOAS: a reality check

Fielding's dissertation (2000) defines REST with "hypermedia as the engine of application state": responses
carry links that tell the client what it can do next, so clients need only an entry URL. In practice almost no
public JSON API is hypermedia-driven in the full sense, because clients are written against documentation and
generated SDKs, not discovered at runtime, and hardcoding URL templates is what everyone does. What is
worth taking: (1) **links for pagination** (`next`) and for the `Location` of created resources and
operations (RFC 8288 Web Linking), (2) **embedding permitted actions** where authorization state is complex
(`"actions": ["cancel","refund"]` spares every client from re-implementing your business rules), and (3) full
URLs rather than IDs when you may later move resources across hosts. Do not invest in generic hypermedia
clients unless you control and need long-lived clients.

## 7. Versioning and compatibility

### 7.1 What counts as breaking

A change is breaking if some correct existing client stops working. For a **response** (consumers read):
removing or renaming a field; changing a field's type, format, units or meaning; making an optional field
sometimes absent; narrowing an enum's possible values is safe, but **adding** an enum value is breaking for
clients with exhaustive matches (document "unknown enum values must be tolerated" from v1, or it is a trap);
changing the default sort order; changing pagination semantics; tightening latency or rate limits materially.
For a **request** (producers send): adding a new *required* field; removing an accepted field or value;
tightening validation; changing the meaning of a default. Adding an optional request field or a new response
field is non-breaking only if clients are tolerant readers. Changing error codes or message text is breaking
for anyone who parses them (Hyrum). Behaviour changes are the worst, because no schema diff will catch them:
that is why contract tests (section 11) exist.

Directions matter. **Backward compatible**: new code reads old data. **Forward compatible**: old code reads
new data. For an API consumed by clients you don't control you need both across the support window. For a
message on a log (Kafka), consumers of old messages will exist for as long as retention, so you need
backward compatibility of the new schema with all retained history, and you must define whether producers or
consumers upgrade first (which determines which direction is needed).

### 7.2 Versioning strategies

| Strategy | Example | Strengths | Weaknesses |
|---|---|---|---|
| URL path | `/v1/orders` | visible, cacheable, trivially routed | version is per whole API, forces big-bang `v2`; clients hold stale `v1` forever |
| Header / media type | `Accept: application/vnd.acme.v2+json` | clean URLs, per-resource versioning | hard to test with a browser, caches need `Vary` |
| Date-based, pinned per account | `Stripe-Version: 2024-06-20` | small incremental changes, each account pinned; upgrades opt-in | server carries compatibility shims for every version; needs a transformation pipeline |
| Additive evolution only ("no versions") | GraphQL deprecation, protobuf | no migrations | accumulates cruft; requires strict discipline |

Practical policy: evolve **additively** as long as possible; reserve a new major version for genuinely
incompatible redesigns; publish a deprecation policy (minimum 6-12 months for public APIs), emit the `Sunset`
header (RFC 8594) and a deprecation signal on deprecated endpoints, and measure per-version traffic by client
so that "who still uses v1" is a query, not a guess. Stripe's model (dated versions, each request transformed
back from the newest internal shape to the account's pinned version by a chain of per-change modules) is a
known way to make rolling changes cheap for clients at a cost on the server; it is only worth it with a large
external developer base.

### 7.3 Protobuf compatibility rules

Facts about the wire format that drive the rules: a field is identified on the wire by its **number** (and
wire type), never its name; fields 1-15 encode their tag in one byte, 16-2047 in two; unknown fields are
preserved by modern protobuf runtimes (proto3 since 3.5) so a middle service round-trips fields it does not
know; default values (0, empty, false) are not serialized in proto3 unless `optional`; field numbers 19000
through 19999 are reserved by the implementation.

Safe: add a new field with a new number; remove a field **and** `reserved` its number and name; rename a field
(the wire is unaffected, though JSON mappings and generated code are); add an enum value (proto3 enums are
open: unknown values are kept as integers) provided consumers handle unknown; widen between wire-compatible
integer types (`int32`, `int64`, `uint32`, `uint64`, `bool` share the varint encoding, with truncation risk
when narrowing).
Unsafe: **reusing a field number** for a different meaning (the cardinal sin: old data decodes into the wrong
field); changing a field's number; changing a type between incompatible wire types (for example `int32` to
`string`, or `int32` to `sint32`, which uses zigzag encoding and is not compatible); moving a field into or
out of a `oneof` inappropriately; changing `repeated` to singular casually (packed encoding makes some of these
work and some not; treat as breaking); making semantic changes to a field without a new field.

Tooling: run a schema breaking-change detector in CI (the `buf breaking` command is the standard tool for
protobuf) against the main branch's schema, so the review of a breaking change is mechanical. For JSON APIs the
equivalent is an OpenAPI diff in CI. Lab 5 has you do the same by hand first.

### 7.4 A versioned message in Rust (no serde)

The hand-rolled version of what a schema registry plus codegen gives you: an explicit version tag, per-version
decode, and an upcast so business logic sees one shape.

```rust
#[derive(Debug, PartialEq)]
enum OrderPlaced {
    V1 { order_id: u64, total_cents: u64 },
    // v2 adds currency. A v1-only reader rejects tag 2 (UnknownVersion), so rollout order is
    // "upgrade consumers first, then producers".
    V2 { order_id: u64, total_cents: u64, currency: [u8; 3] },
}

#[derive(Debug, PartialEq)]
enum DecodeError { Short, UnknownVersion(u8) }

impl OrderPlaced {
    fn encode(&self) -> Vec<u8> {
        let mut b = Vec::new();
        match self {
            OrderPlaced::V1 { order_id, total_cents } => {
                b.push(1);
                b.extend_from_slice(&order_id.to_be_bytes());
                b.extend_from_slice(&total_cents.to_be_bytes());
            }
            OrderPlaced::V2 { order_id, total_cents, currency } => {
                b.push(2);
                b.extend_from_slice(&order_id.to_be_bytes());
                b.extend_from_slice(&total_cents.to_be_bytes());
                b.extend_from_slice(currency);
            }
        }
        b
    }
    fn decode(b: &[u8]) -> Result<Self, DecodeError> {
        let (&v, rest) = b.split_first().ok_or(DecodeError::Short)?;
        let u64_at = |o: usize| -> Result<u64, DecodeError> {
            Ok(u64::from_be_bytes(rest.get(o..o + 8).ok_or(DecodeError::Short)?.try_into().unwrap()))
        };
        match v {
            1 => Ok(OrderPlaced::V1 { order_id: u64_at(0)?, total_cents: u64_at(8)? }),
            2 => {
                let c = rest.get(16..19).ok_or(DecodeError::Short)?;
                Ok(OrderPlaced::V2 { order_id: u64_at(0)?, total_cents: u64_at(8)?, currency: [c[0], c[1], c[2]] })
            }
            n => Err(DecodeError::UnknownVersion(n)),
        }
    }
    /// Upcast to the newest shape so business logic handles one variant.
    fn upcast(self) -> (u64, u64, [u8; 3]) {
        match self {
            OrderPlaced::V1 { order_id, total_cents } => (order_id, total_cents, *b"USD"),
            OrderPlaced::V2 { order_id, total_cents, currency } => (order_id, total_cents, currency),
        }
    }
}

fn main() {
    let old = OrderPlaced::V1 { order_id: 7, total_cents: 1999 }.encode();
    let new = OrderPlaced::V2 { order_id: 7, total_cents: 1999, currency: *b"EUR" }.encode();
    println!("{:?}", OrderPlaced::decode(&old).unwrap().upcast());   // (7, 1999, "USD")
    println!("{:?}", OrderPlaced::decode(&new).unwrap().upcast());   // (7, 1999, "EUR")
    println!("{:?}", OrderPlaced::decode(&[9, 0]));                  // Err(UnknownVersion(9))
    println!("{:?}", OrderPlaced::decode(&old[..5]));                // Err(Short)
}
```

The design question the snippet exposes: a closed version tag makes old readers **reject** new messages, which
is safe but couples rollout order. Formats with skippable unknown fields (protobuf, or length-prefixed
tag-length-value) let old readers ignore additions, which is why they are the better choice for long-lived
event logs. The **upcaster** (convert every old version to the latest shape at read time) is the standard
technique in event-sourced systems, where old events can never be rewritten.

**Expand and contract** (parallel change) is the process version of the same idea for any breaking change,
including database columns: (1) expand: add the new field/column/endpoint alongside the old, dual write;
(2) migrate: backfill and move readers one by one; (3) contract: remove the old once telemetry shows zero use.
Each step is independently deployable and reversible, so no step requires a coordinated release.

## 8. Discovery, configuration, gateways, meshes, BFFs

**Service discovery** answers "which addresses serve service X right now?". Options: static config (fine for 3
services); DNS (Kubernetes `Service` gives a stable virtual IP via kube-proxy, a *headless* service returns
pod IPs for client-side balancing; DNS TTLs and client caching delay failover, a classic source of
"we failed over but the client kept hitting the dead IP for 60 s"); a registry with health checks (Consul,
etcd-backed systems); or the mesh control plane. **Client-side load balancing** (the client holds the endpoint
list and picks with round-robin, least-request or power-of-two-choices) removes a hop but puts the logic and
health-tracking in every client; **server-side** (L4/L7 proxy) centralizes it at the cost of a hop and a
shared failure domain. For gRPC/HTTP/2, per-connection L4 balancing is not enough (section 5.2).

**Configuration** should be separated from code, environment-specific, versioned, auditable, and
rolled out progressively like code, since a bad config push is as dangerous as a bad deploy and has caused
large public outages. Distinguish static config (read at start), dynamic config (watched at runtime; needs a
last-known-good fallback if the config service is down), feature flags (per-user or percentage), and secrets
(rotated, never in the repo).

**API gateway**: a single entry point that handles cross-cutting edge concerns: TLS termination,
authentication, coarse authorization, rate limiting, request routing, protocol translation, caching, and
request logging and tracing. Keep **business logic out of it**; a gateway that composes and transforms domain
data becomes a monolith in front of your microservices and a bottleneck for every team. It is a single point
of failure and must be deployed redundantly and capacity-planned for the sum of all traffic; adds roughly
0.2-2 ms (approximate) and a failure domain.

**BFF**: per client type, owned by that client's team, aggregating backend calls so the mobile app makes one
call instead of six over a 100 ms mobile network (saving ~500 ms of round trips). It prevents backends from
growing client-specific endpoints. Cost: duplication between BFFs; mitigate by pushing shared logic down into
backend services.

**Service mesh and sidecars**: a proxy per pod terminates mTLS (workload identity, encryption in transit),
enforces timeouts/retries/circuit breaking, balances requests at L7, and emits uniform metrics and traces, so
those policies are not re-implemented in each language. Costs: extra CPU and memory per pod (tens of MB per
sidecar, approximate), added latency per hop (the sidecar is traversed twice per call: roughly 0.5-3 ms at
p99, approximate, measure it), a control plane to operate and upgrade, debugging in two layers, and config
power that can take down a cluster. Istio also offers an "ambient" sidecarless mode that moves L4 functions to
a per-node proxy. Adopt a mesh when you have dozens of services, a polyglot stack, and a hard mTLS or uniform
policy requirement; for fewer than ~10 services, a client library plus a gateway is often enough. Remember
that **mesh retries multiply with application retries** (section 2): inventory where retries happen.

```mermaid
flowchart TD
  U["Mobile / Web / Partner"] --> GW["API gateway<br/>TLS, authn, rate limit, routing"]
  GW --> BFFm["Mobile BFF"]
  GW --> BFFw["Web BFF"]
  GW --> PUB["Public API (partners)"]
  BFFm --> S1["orders"]
  BFFm --> S2["catalog"]
  BFFw --> S1
  BFFw --> S3["identity"]
  PUB --> S1
  S1 -. "events" .-> K[("event log")]
  K -.-> S4["billing"]
  K -.-> S5["search indexer"]
```

## 9. Repos, builds and teams

| | Monorepo | Polyrepo |
|---|---|---|
| Atomic cross-service refactor | one commit, one review | N coordinated PRs, version skew in between |
| Dependency management | one version of each library (no diamond) | per-repo; drift; "which version runs where" |
| Build/test cost | needs affected-target detection and caching (Bazel, Nx, etc.) or CI time grows with total size | small and fast per repo |
| Ownership/permissions | CODEOWNERS; coarse repo-level access | natural per-repo access control |
| Independent deployability | still achievable, deploy per directory | natural, but easy to *pretend* |
| Failure mode | one broken main blocks all; tooling investment; slow clone | contract drift; duplicated tooling; cross-cutting change takes months |

The repository layout does not create or destroy service independence; it changes the **cost of
coordination**. A monorepo makes breaking an internal API cheap to fix everywhere, which is why it pairs well
with a modular monolith and with internal-only services. Polyrepo hardens boundaries for services consumed by
external parties. Whatever you choose, enforce: no shared "common" library of domain models between services
(it is a distributed monolith's spine; share only schemas/contracts and tiny infrastructure libraries), and
ownership recorded per directory or repo.

Team scaling arithmetic: communication paths in a group of `n` people grow as `n(n-1)/2` (10 people: 45; 50
people: 1,225). Boundaries exist to cut that number: services or modules owned by teams of 5-9 reduce
coordination to the contracts between teams. This is the quantitative core of Conway's law and Team Topologies
(Skelton and Pais, 2019): stream-aligned teams own a flow of change end to end; platform teams reduce their
cognitive load; keep each team's cognitive load within what it can hold. If a team must understand more
services than it can reason about, the architecture is too fine-grained for the organization.

## 10. Migrations without stopping the world

```mermaid
sequenceDiagram
  participant C as Client
  participant F as Facade (router)
  participant O as Old monolith
  participant N as New service
  C->>F: GET /orders/17
  Note over F: stage 1: 100% to old
  F->>O: GET /orders/17
  O-->>F: 200
  Note over F: stage 2: shadow (dark launch)
  F->>O: GET /orders/17
  F-->>N: copy (response discarded, diffed)
  Note over F: stage 3: canary 1% then 10% then 100% to new
  F->>N: GET /orders/17
  N-->>F: 200
  Note over F: stage 4: old path removed
```

* **Strangler fig** (Fowler, 2004; the full treatment is in Newman, *Monolith to Microservices*, 2019): put a
  routing facade in front, move one capability (by route or by tenant) at a time, and delete the old code when
  traffic reaches zero. The migration is incremental and reversible per step; the unit of value is "one
  slice moved", not "all done". Pitfalls: the facade becomes permanent; data synchronization between old and
  new during coexistence (dual write is dangerous; prefer change-data-capture from the old database to the new
  store, or make the new service the owner and have the old code call it); the last 10% (odd cases) taking
  longer than the first 90%.
* **Branch by abstraction**: when the thing to replace is deep inside, introduce an abstraction (an
  interface, the port) over it in trunk, build the new implementation behind it, switch with a flag, then
  remove the old implementation and perhaps the abstraction. It allows continuous integration without a
  long-lived branch.
* **Parallel run** (and shadow traffic): send the same request to old and new, return the old result, and
  compare results offline (GitHub's open-source Scientist library popularized the experiment-and-compare
  shape). Differences are bugs in one of them; the diff rate is the readiness metric (promote at, say, under
  0.01% unexplained diffs). It does not work directly for side-effecting writes: the shadow must write to a
  sandbox or be a dry run.
* **Dark launch**: ship code to production disabled or invisible to users (feature flag at 0%, or shadow-only)
  to test with real data and load before exposure. Combine with percentage rollout, per-tenant rollout, and a
  kill switch that is tested.
* **Data migration**: expand and contract on the schema; backfill in throttled batches; verify with
  checksums (`sdm util checksum`) and row counts; keep the old store writable until the switch is proven,
  then flip reads before writes; plan the rollback including data written to the new store.

Rollback discipline: every step has an answer to "how do we go back in under 10 minutes, and what happens to
data written meanwhile?". If the answer is "we can't", the step needs more staging.

## 11. Contracts, testing and decisions

**Contract testing**: a suite of black-box HTTP tests that any implementation of the API must pass. In this
module's project the same suite runs against the modular monolith and the 3-service version: that is the
definition of "the same product". Consumer-driven contracts (Pact is the best known tool) invert authorship:
each consumer records the requests and the minimal response it relies on; the provider's CI replays them, so a
provider learns which consumers a change would break before release. The suite should be language-agnostic
(curl/HTTP-level plus `sdm load http` for the non-functional contract such as "p99 under 150 ms at 200 rps").

**Technical debt** is a decision with an interest rate, not a moral failure (Ward Cunningham's metaphor).
Classify it as deliberate or inadvertent and prudent or reckless (Fowler's quadrant). Track it with the cost
it imposes (hours per week lost, incident frequency), not with a feeling. Pay it when the interest exceeds
the principal and when the code is on the path of planned change; not otherwise.

**ADRs (architecture decision records)**: Nygard's 2011 post "Documenting Architecture Decisions" proposed
short immutable documents per decision: title, status (proposed, accepted, superseded by NNNN), context
(the forces, quantified), decision, consequences (including negative ones). Properties that make them
work: one decision each, written at decision time, stored in the repo beside the code, never edited after
acceptance (supersede instead), and always listing the rejected alternatives with why. The ADR you will write
in the project follows exactly that structure; see `templates/design-doc.md` for the larger document it
feeds.

**Build versus buy**: build when the capability is your differentiator, when existing products fit badly and
you can describe the gap precisely, or when the vendor risk (lock-in, price, availability) outweighs build
cost. Buy (or adopt open source) for commodity capabilities (auth, payments, email, search, observability).
Quantify total cost of ownership: build cost is only 10-30% of lifetime cost (approximate and contested; the
rest is maintenance, on-call and opportunity cost); a vendor's price is per-unit and grows with you; plan the
exit (data export, abstraction behind a port so a replacement is an adapter). Counter-example: buying
a managed service you then wrap in so many custom workarounds that you have built it anyway.

**Evolutionary architecture and fitness functions** (Ford, Parsons, Kua, *Building Evolutionary Architectures*):
an architecture is something you continuously verify. A **fitness function** is an automated check of an
architectural property: "module `billing` imports nothing from `orders` internals" (a dependency lint),
"p99 of `GET /orders` under 120 ms at 500 rps" (a load test in CI), "no table has more than one owning
schema" (a SQL check), "no service in the critical path has a synchronous chain deeper than 3" (a trace
analysis), "cold start under 400 ms", "monthly cost per 1,000 requests under $X". They turn architecture
decisions from documents into tests that fail the build, which is how modularity survives a 3-year-old
codebase with 80 contributors.

## 12. Multi-tenancy and cost at the architecture level

### 12.1 Multi-tenancy

Isolation spectrum (the terms "silo", "pool" and "bridge" are from AWS's SaaS guidance):

| Model | Description | Isolation | Cost per tenant | Ops | Noisy neighbor |
|---|---|---|---|---|---|
| Silo | dedicated stack/database per tenant | strongest (security, perf, compliance) | highest | O(tenants) unless fully automated | none |
| Bridge | shared app, separate schema or database per tenant | strong data isolation | medium | schema migrations multiply by tenant count | partial (shared compute) |
| Pool | shared everything, `tenant_id` column | weakest by default (must be enforced) | lowest | one schema | worst; needs limits |

Mechanisms for pool: every table carries `tenant_id`, part of every index prefix and every unique key; a
single choke point sets the tenant context per request; Postgres row-level security (`CREATE POLICY ... USING
(tenant_id = current_setting('app.tenant_id')::bigint)`) enforces it in the database as a backstop against an
application bug that forgets a `WHERE`; the cross-tenant leak is the failure to fear most, and a tenant-isolation
test (create data as tenant A, attempt every read endpoint as tenant B) is a mandatory contract test. **Noisy
neighbor** controls: per-tenant rate limits and concurrency limits, per-tenant quotas, fair queueing, per-tenant
connection caps, and routing the largest tenants to dedicated resources (a hybrid: pool for the long tail,
silo for the top 1%). Tenant sizes are heavy-tailed (Zipf-like): shard by tenant and expect one shard to hold
the whale. Cells (section 3.9) generalize this: a cell is a silo for a *group* of tenants, with `1/N` blast
radius; moving a tenant between cells is the operational capability to build early.

### 12.2 Cost architecture

Cost is an architectural property, measured and designed like latency. Components to model: compute (instance
hours, requests, GB-seconds), storage (GB-month plus IOPS), **data transfer** (cross-AZ traffic is billed in
both directions on major clouds, about $0.01/GB each way on AWS at time of writing; cross-region and internet
egress cost several to ten times more; approximate, check current pricing), managed-service premiums
(commonly 1.5-3x the raw instance), and people (on-call, platform headcount). Architecture effects:

* Splitting a service across AZs for availability makes every chatty internal call a cross-AZ bill:
  1 TB/day of cross-AZ traffic is about $20/day (both directions at $0.01 each), $600/month (approximate).
  A chatty microservice mesh can generate more transfer cost than compute cost. Zone-aware routing helps.
* Fan-out multiplies cost: a feature that triggers 6 internal calls per request multiplies per-request cost
  roughly by the call count plus the per-call overhead (sidecar CPU, serialization).
* Serverless crossover: per-request price versus an always-on instance has a break-even utilization; compute
  it for your workload rather than trusting slogans (lab 3 has a spreadsheet exercise).
* Log, metric and trace volume often becomes a top-three cost line in microservice systems (cardinality and
  retention); sample traces, cap label cardinality.
* Cost per tenant and per request as fitness functions: if unit cost rises as you scale, the architecture
  has a super-linear component.

## 13. Failure modes and how they present

| Failure mode | Symptoms and metrics | Root cause | Mitigation |
|---|---|---|---|
| Distributed monolith | deploys need coordination; incidents cascade; changes touch many repos | boundaries cut through aggregates; shared DB; shared domain library | merge or re-cut; data ownership; consumer-driven contracts |
| Retry storm / metastable failure | error rate rises, load on the failing dependency goes up (not down), stays high after the trigger is gone | retries at multiple layers, no budgets, no backoff or jitter | retry budget (about 10%), retry at one layer, deadlines, load shedding, circuit breaker |
| Cascading failure via slow dependency | thread/connection pools exhausted upstream; p99 of everything rises; service A errors while B is merely slow | no timeouts or too-long timeouts; no bulkheads | timeouts less than caller's deadline; per-dependency concurrency limits; fallback or fail fast |
| Chatty services | high p50 for simple user flows; hop count per request large; cross-AZ bill | fine-grained boundary; N+1 across services | coarser APIs, batch endpoints, BFF, local read models |
| Contract drift / version skew | client errors only in production after a deploy; unknown-enum crashes | breaking change slipped in; no contract tests | schema diff in CI; consumer-driven tests; tolerant reader; expand/contract |
| Duplicate side effects | double charges, duplicate emails after timeouts | at-least-once plus non-idempotent handler | idempotency keys, natural keys, outbox plus idempotent consumers |
| Lost events | state changed but downstream never learned | dual write (commit then publish) | transactional outbox, CDC |
| Poison message | one consumer partition stuck, lag growing, same message retried forever | handler throws on a malformed message | bounded retries, DLQ, alert on DLQ depth, schema validation at the producer |
| Pagination anomalies | duplicates or missing items in lists; slow deep pages | offset on a mutating table; unindexed sort | keyset cursors with unique tiebreaker; index per sort |
| Gateway as bottleneck | gateway CPU saturation, all APIs slow together | business logic or per-request fan-out in the gateway | slim gateway; horizontal scale; push logic to BFF/services |
| Mesh misconfiguration | sudden 503/UF/UH errors across namespaces after a policy change | global config blast radius; double retries | staged rollout of mesh config; limits; dry-run |
| Cross-tenant leak | tenant sees another's data | missing `tenant_id` predicate | RLS backstop, isolation contract tests |
| Big-bang migration stall | no value shipped for months; two systems to maintain | no incremental slices | strangler, one slice at a time, parallel run, kill criteria |

## 14. Labs and project (overview; details in `labs.md` and `project.md`)

All exercises are language-agnostic: implement in whatever language you like; the starting specs, contracts
and acceptance tests are expressed as HTTP, SQL, files and metrics. The `sdm` toolbox (see `tools/CONTRACT.md`)
generates data and load, and the Compose stacks (see `infra/README.md`) provide Postgres (port 5432),
HAProxy, observability and others.

1. **Lab 1: Modularize a monolith.** Given a language-agnostic spec of a monolith (an e-commerce backend with
   users, catalog, orders, billing in one schema) and an HTTP contract suite (curl scripts plus expected
   responses; load via `sdm load http`), refactor it into a modular monolith with module-private schemas,
   enforced by DB roles. Fitness function: a SQL check that no module's role can read another's tables, plus a
   co-change analysis of a provided commit history. Falsifiable expectation: the contract suite passes
   unchanged and p99 at 200 rps is within 10% of the baseline.
2. **Lab 2: Extract a service.** Extract one module (billing or catalog) behind HTTP using the port seam, with
   the data moved to its own database. Run the same contract suite. Add a strangler facade (HAProxy from
   `infra/compose/haproxy.yml` or your own) that routes by path with a percentage split.
3. **Lab 3: Price the network boundary.** Put `sdm proxy` between the monolith and the extracted service and
   inject 0.5/2/10 ms latency, 1% and 5% drops, and a blackhole. Measure p50/p99 at fixed `sdm load http`
   rates and compare to the serial-availability and tail-amplification formulas. Then add timeouts, a bounded
   retry and a circuit breaker and re-measure; reproduce a retry storm and flatten it with a budget.
   Includes the serverless-vs-provisioned cost break-even spreadsheet.
4. **Lab 4: Pagination at 20M rows.** `sdm gen orders --count 20m --seed 11 --format csv` into Postgres,
   `\copy`, index, then compare offset (pages at 1, 1,000, 100,000, 400,000) against keyset with `EXPLAIN
   (ANALYZE, BUFFERS)` and `pgbench` custom scripts; insert rows concurrently to observe duplicates with offset
   and none with keyset. Expected: offset latency grows roughly linearly with depth (seconds at the deep end);
   keyset stays roughly flat (low milliseconds, hardware-dependent).
5. **Lab 5: Compatibility drills.** A set of schema diffs (OpenAPI/JSON Schema fragments and `.proto` files)
   where you classify each change as backward-compatible, forward-compatible, both or breaking, and justify
   with a concrete failing client; then fix the breaking ones with expand/contract.
6. **Lab 6: Idempotent POST.** Implement `POST /payments` with `Idempotency-Key`, backed by Postgres with a
   unique constraint. A replay test harness (curl plus `sdm load http` with `--header "Idempotency-Key: ..."`)
   fires duplicates concurrently and with injected failures via `sdm proxy` (drop after request sent, before
   response). Pass criterion: exactly one row in `payments` per key, identical response bodies on replay, 422
   on fingerprint mismatch, 409 during in-flight.

**Project: one product, two architectures.** Build the "same" product (a marketplace with identity, catalog,
orders and billing) twice against one HTTP contract: (A) a modular monolith, (B) three services (for example
identity+catalog, orders, billing) with separate databases. A single black-box contract suite must pass on
both. Compare under a defined load profile (read-heavy 90/10 mix, a 20x burst from `gen events --burst`, and
a dependency failure injected with `sdm proxy`): p50/p99 latency, error rate under failure, deploy and
rollback time, lines of operational config, and a team-scaling model (how many engineers before each
architecture's coordination cost dominates, with explicit assumptions). Deliver an ADR-backed decision record
(at least 5 ADRs, each with rejected alternatives) and the design document from `templates/design-doc.md`.

## 15. Day-by-day plan (8 days, 1.5-3 hours each)

| Day | Reading (this lesson) | Hands-on | Output |
|---|---|---|---|
| 1 | Sections 1-3 | `labs.md` Lab 1 part 1: run baseline monolith, record p50/p99 with `sdm load http` | baseline numbers; list of seams |
| 2 | Section 4 (boundaries, DDD, data ownership) | Lab 1 part 2: module-private schemas, role-based enforcement, co-change analysis | modular monolith passing the contract suite |
| 3 | Section 5 (communication) | Lab 2: extract a service, strangler facade; Lab 3 setup | extracted service passing the contract suite |
| 4 | Sections 8 and 10 (gateway, mesh, migrations) | Lab 3: inject latency/loss with `sdm proxy`, timeouts, retries, circuit breaker; retry storm | table: injected fault vs observed metrics vs formula |
| 5 | Section 6.1-6.2 (resources, pagination) | Lab 4: 20M-row load, offset vs keyset, duplicates under writes | `EXPLAIN` evidence; latency-vs-depth chart |
| 6 | Sections 6.3-6.11 (idempotency, errors, ETags, rate limits, webhooks, bulk) | Lab 6: idempotent POST with replay harness | passing replay test, failure-injection log |
| 7 | Section 7 (compatibility) and 11 | Lab 5: compatibility drills; start `drills.md` | classified diffs with failing-client justifications |
| 8 | Sections 9, 11-13 | `project.md`: architecture decision session, first 3 ADRs, kickoff of both builds; finish `drills.md` and `review.md` | ADR drafts; project plan. The project itself takes several further sessions. |

`labs.md`, `project.md`, `drills.md` and `review.md` are the companion files; do the labs in the order above.

## 16. Anti-patterns and interview traps

* **Microservices as a starting point.** "We'll be web scale." Unclear domain plus network boundaries means
  you freeze wrong boundaries in contracts. Say: modular monolith first, extract on evidence.
* **Shared database between services**, or a shared `common` domain library. Both are coupling in disguise.
* **Nano-services**: one function per service. The network cost exceeds the work; the team is crushed by
  deployment overhead.
* **Synchronous chains for everything**; availability is the product of the chain (section 2).
* **Distributed transactions by 2PC across services** as the default. Use sagas and outbox, and design the
  business process to tolerate compensation. (Explain why: 2PC blocks on coordinator failure and couples
  availability.)
* **Dual writes** to a DB and a broker.
* **Retry everywhere with no budget** and no idempotency.
* **Offset pagination on large mutable data**; counting rows on every list call.
* **A 200 response with an error body**, error text parsed by clients, no stable error codes.
* **Versioning by hope**: no consumer inventory, no deprecation policy, no per-client traffic metrics.
* **Business logic in the gateway or the ESB.**
* **Golden hammer events**: event sourcing for a CRUD admin tool.
* **Premature cells or multi-region.** Multiplies fixed cost before you have a blast-radius problem.
* **Cargo-culting Netflix/Google/Uber.** Their constraints (thousands of engineers, planet-scale traffic) are
  not yours. The question is always "what are *our* forces?".
* **Architecture without fitness functions**: decisions decay silently.

Interview traps: (1) answering "microservices" to "design X" before asking about team size, scale and domain
clarity; (2) forgetting the consistency story when splitting a transaction across services (ask "what happens
if step 3 fails after step 2 succeeded?"); (3) hand-waving "we'll use a queue" without discussing
ordering, duplicates, poison messages and lag; (4) designing an API without pagination, idempotency, error
model, rate limits and versioning (these five are the checklist a staff interviewer is probing for);
(5) not stating what you would measure to know the decision was wrong; (6) not giving a rollback or migration
path from the current state; (7) proposing a rewrite where a strangler would do.

## 17. Further reading

* Sam Newman, *Building Microservices* (2nd ed., 2021) and *Monolith to Microservices* (2019).
* Eric Evans, *Domain-Driven Design* (2003); Vaughn Vernon, *Implementing Domain-Driven Design* (2013).
* Martin Kleppmann, *Designing Data-Intensive Applications* (2017): chapters on encoding and evolution, replication, and stream processing.
* Neal Ford, Rebecca Parsons, Patrick Kua, *Building Evolutionary Architectures* (2nd ed. with Pramod Sadalage, 2022); Mark Richards and Neal Ford, *Fundamentals of Software Architecture* (2020).
* Matthew Skelton and Manuel Pais, *Team Topologies* (2019).
* Michael Nygard, *Release It!* (2nd ed., 2018) for timeouts, bulkheads, circuit breakers; and "Documenting Architecture Decisions" (2011).
* Chris Richardson, *Microservices Patterns* (2018): sagas, outbox, CQRS.
* Gregor Hohpe and Bobby Woolf, *Enterprise Integration Patterns* (2003).
* John Ousterhout, *A Philosophy of Software Design* (2018).
* JJ Geewax, *API Design Patterns* (2021); Google's API Improvement Proposals (AIP-151 long-running operations, AIP-155 request identification, AIP-158 pagination, AIP-180 backward compatibility).
* Roy Fielding, "Architectural Styles and the Design of Network-based Software Architectures" (doctoral dissertation, 2000).
* Melvin Conway, "How Do Committees Invent?" (1968); David Parnas, "On the Criteria To Be Used in Decomposing Systems into Modules" (1972); Hector Garcia-Molina and Kenneth Salem, "Sagas" (1987).
* Jeffrey Dean and Luiz Andre Barroso, "The Tail at Scale" (CACM, 2013).
* Alistair Cockburn, "Hexagonal Architecture" (2005); Robert C. Martin, *Clean Architecture* (2017).
* Martin Fowler's articles: "StranglerFigApplication", "MonolithFirst", "Microservices" (with James Lewis, 2014), "Parallel Change", "TolerantReader".
* RFC 9110 (HTTP semantics), RFC 9111 (HTTP caching), RFC 9457 (Problem Details), RFC 6585 (429), RFC 8288 (Web Linking), RFC 8594 (Sunset header).
* Google, *Site Reliability Engineering* (2016): chapters on handling overload and addressing cascading failures.
* Amazon Builders' Library articles on timeouts, retries and backoff with jitter, and shuffle sharding.
