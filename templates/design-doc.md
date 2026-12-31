# Design doc: <System or feature name>

<!--
HOW TO USE THIS TEMPLATE
* Copy this file next to your project (for example `my-solution/design.md`) and fill in every section.
* Delete the guidance comments as you go, but keep the section headings: reviewers look for them.
* Write for a skeptical senior engineer who was not in the room. Prefer numbers over adjectives, tables over
  paragraphs for comparisons, and pictures (Mermaid) for structure.
* A section may say "Not applicable because ...", but never be empty.
* Length: 4-10 pages for a module project; longer for capstones. Cut anything that does not support a decision.
* Every number needs a unit and either a derivation or a measurement (cite the lab, command and seed).
-->

| Field | Value |
|---|---|
| Author | |
| Status | Draft / In review / Accepted / Superseded |
| Date | |
| Reviewers | |
| Module / project | |
| Related ADRs | |

## 1. Summary

<!-- 3-6 sentences: what is being built, for whom, the key constraint, and the headline decision.
A reader should be able to stop here and know whether they care. -->

## 2. Requirements

### 2.1 Context and goals

<!-- The problem and why it matters now. Who are the users? What is the success metric? -->

### 2.2 Functional requirements

<!-- Numbered, testable, in user terms. FR1, FR2, ... Prioritize: must / should / could. -->

| ID | Requirement | Priority |
|---|---|---|
| FR1 | | Must |

### 2.3 Non-functional requirements

<!-- Make each one measurable. If the project handout gives SLOs, copy them here exactly.
Cover: scale (users, QPS), latency (percentile + threshold), availability (nines, measured how), durability
(RPO), recovery (RTO), consistency (which model, where), security/privacy, cost, operability. -->

| ID | Attribute | Target | How measured |
|---|---|---|---|
| NFR1 | Latency | p99 < ___ ms at ___ QPS | `sdm load http ...` |
| NFR2 | Availability | ___ % over ___ | |
| NFR3 | Durability | RPO ___ | |
| NFR4 | Consistency | | |

### 2.4 Non-goals and constraints

<!-- What you are explicitly not solving. Fixed technology or budget constraints. Assumptions that, if
wrong, invalidate the design. -->

## 3. Estimation

<!-- Back-of-envelope. Show your work. State every assumption. Round to one significant figure, keep units.
Compare to the single-node ceilings in CHEATSHEET.md to decide whether one node is plausible.
Add a sensitivity note: which assumption, if 3x wrong, changes the design? -->

| Quantity | Assumption / formula | Result |
|---|---|---|
| Users (total, DAU) | | |
| Requests per user per day | | |
| Average QPS (read / write) | requests per day / 86,400 | |
| Peak QPS | average x peak factor ___ | |
| Record size | | |
| Storage per year (with replication, indexes) | | |
| Bandwidth in / out | QPS x bytes x 8 | |
| Cache working set | | |
| Servers / shards / partitions | peak QPS / (per-node QPS x target utilization) | |

Key takeaways: <!-- e.g. "reads dominate 100:1, so we optimize reads; storage fits one node for 2 years, so sharding is not needed on day one." -->

## 4. API

<!-- Public interface first. For each endpoint or message: method, path (or topic), request, response, errors,
auth, idempotency, pagination, rate limits, versioning. Use examples with curl and JSON. Note which calls are
safe to retry. Keep it language-agnostic. -->

```http
POST /v1/example
Idempotency-Key: <uuid>
Content-Type: application/json

{ "field": "value" }
```

| Endpoint | Purpose | Idempotent? | Auth | Notes |
|---|---|---|---|---|
| | | | | |

## 5. Data model

<!-- Entities, keys, relationships, access patterns, and the store(s) chosen. Start from the queries, not the
tables: list the top access patterns with their frequency, then show how the model serves each one. -->

### 5.1 Access patterns

| # | Access pattern | Frequency (QPS) | Latency target | Served by (index / key) |
|---|---|---|---|---|
| 1 | | | | |

### 5.2 ERD

<!-- Replace the stub. Include cardinalities, primary keys (PK), foreign keys (FK), unique constraints. Show
only attributes that matter for the discussion. -->

```mermaid
erDiagram
  USER ||--o{ ORDER : places
  ORDER ||--|{ ORDER_ITEM : contains
  PRODUCT ||--o{ ORDER_ITEM : "appears in"
  USER {
    bigint id PK
    text email UK
    timestamptz created_at
  }
  ORDER {
    bigint id PK
    bigint user_id FK
    text status
    bigint total_cents
    timestamptz created_at
  }
  ORDER_ITEM {
    bigint order_id PK, FK
    int line_no PK
    bigint product_id FK
    int quantity
    bigint unit_price_cents
  }
  PRODUCT {
    bigint id PK
    text sku UK
    text title
    bigint price_cents
  }
```

### 5.3 Schema decisions and trade-offs

<!-- Normalization level and every deliberate denormalization with its justification (numbers!). Key choices
(natural vs surrogate, UUID vs sequential vs time-ordered), indexes, partitioning/shard key, constraints,
retention and archival, migration approach. -->

| Decision | Alternatives | Why | Cost |
|---|---|---|---|
| | | | |

## 6. Architecture

<!-- A diagram of components and data flow, then the walk-through of the main use cases (and the
failure-free path first). Name each component's responsibility, state (stateless or stateful), scaling axis,
and technology. Show synchronous vs asynchronous boundaries, caches, queues, and external dependencies. -->

```mermaid
flowchart LR
  Client --> LB[Load balancer]
  LB --> App1[App instance]
  LB --> App2[App instance]
  App1 --> DB[(Primary database)]
  App2 --> DB
  DB --> Replica[(Replica)]
```

### 6.1 Request flows

<!-- Sequence diagrams for the 2-3 most important flows (for example write path, read path, background job). -->

### 6.2 Component responsibilities

| Component | Responsibility | State | Scales by | Failure behavior |
|---|---|---|---|---|
| | | | | |

## 7. Trade-offs considered

<!-- At least three real decisions. For each: options, criteria (tied to requirements), comparison with
numbers or measurements where possible, the decision, and what would make you revisit. Link to ADRs. -->

### 7.1 <Decision title>

| Option | Pros | Cons | Fit to requirements |
|---|---|---|---|
| A | | | |
| B | | | |

Decision: ___. Revisit if: ___.

## 8. Failure analysis

<!-- Enumerate what can fail and what happens. Cover: each component dying, network partition between
components, slow (not dead) dependency, overload (2x, 10x), data corruption or bad deploy, dependency
outage, region/zone loss, thundering herd after recovery. For each: detection, blast radius, user impact,
mitigation, recovery. Say which ones you tested (and how) and which are paper-only. -->

| # | Failure | Detection (metric / alert) | Blast radius | User impact | Mitigation | Tested? (lab / game day) |
|---|---|---|---|---|---|---|
| 1 | | | | | | |

### 8.1 Overload behavior

<!-- What happens at 1.5x and 10x expected peak? Where do you shed load? What degrades first? -->

### 8.2 Data loss and consistency risks

<!-- Which failures can lose or duplicate data? RPO in each case. Reconciliation strategy. -->

### 8.3 Security and abuse

<!-- Threats relevant to the design (see module 13): authN/Z, tenant isolation, abuse and rate limits, PII. -->

## 9. Capacity plan

<!-- Translate the estimation into a deployment: instance counts, sizes, connection pools, partitions,
memory for caches, disk and growth. Show headroom (N+1, zone loss), the first bottleneck and the order in which
bottlenecks appear as load grows. Include measured results from your load tests next to the predictions. -->

| Resource | Current (sized for) | Peak need | Headroom | First limit and when |
|---|---|---|---|---|
| App tier | | | | |
| Database | | | | |
| Cache | | | | |
| Queue / broker | | | | |
| Network | | | | |

Growth projection: ___ at 3, 6, 12 months; actions triggered at ___ % utilization.

Cost sketch: <!-- order-of-magnitude monthly cost, and the biggest cost driver. -->

## 10. Rollout

<!-- How it ships and how you roll back. Migration from existing systems, data backfill, dual write/read,
feature flags, canary percentages and hold times, success/abort criteria (metrics), runbook links, on-call
readiness, SLO and alerting setup. Include backward-compatible schema steps (expand/contract). -->

| Phase | Scope | Entry criteria | Exit / abort criteria | Rollback |
|---|---|---|---|---|
| 0 | Staging / shadow traffic | | | |
| 1 | 1% canary | | | |
| 2 | 25% | | | |
| 3 | 100% | | | |

## 11. Open questions

<!-- Unresolved decisions, risks, and unknowns, each with an owner and a way to resolve it (experiment,
measurement, review). Be honest: a good design doc is not one with no open questions. -->

| # | Question | Why it matters | How to resolve | Owner / due |
|---|---|---|---|---|
| 1 | | | | |

## Appendix

<!-- Measurement logs (commands, seeds, raw numbers), alternative designs rejected early, glossary,
references. Keep the main text short; put evidence here. -->

### A. Experiments and measurements

| Experiment | Command (with seed) | Result | Conclusion |
|---|---|---|---|
| | | | |

### B. References
