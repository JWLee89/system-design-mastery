# ADR-NNNN: <Short title of the decision, as a noun phrase>

<!--
Architecture Decision Record. One decision per file. Keep it to one page.
Name files `NNNN-title-with-dashes.md` (for example `0007-use-postgres-for-orders.md`) and never renumber.
ADRs are immutable once accepted: to change a decision, write a new ADR that supersedes the old one and
update the old status line only.
Write it at the moment you decide, while the alternatives are fresh. Future readers need the WHY and the
rejected alternatives more than the what.
-->

| Field | Value |
|---|---|
| Status | Proposed / Accepted / Deprecated / Superseded by ADR-NNNN |
| Date | YYYY-MM-DD |
| Deciders | |
| Consulted / informed | |
| Related | design doc section, other ADRs, issues |

## Context

<!-- The forces at play: requirements, constraints, scale numbers, deadlines, team skills, existing
systems. Facts, not opinions. State the problem as a question: "How should we ...?" -->

## Decision drivers

<!-- Ranked list of what matters most (for example write throughput at 5k TPS, operational simplicity, p99 < 100 ms,
strong consistency for balances, team familiarity). Ranking makes the trade-off explicit. -->

1.
2.
3.

## Options considered

### Option 1: <name>

* Description:
* Pros:
* Cons:
* Evidence: <!-- benchmark, lab result, reference, with command and seed if measured -->

### Option 2: <name>

* Description:
* Pros:
* Cons:
* Evidence:

### Option 3: Do nothing / defer

<!-- Always list it. What happens if we do not decide now? -->

## Decision

<!-- "We will ..." in one or two sentences, then why it beats the alternatives against the ranked drivers. -->

## Consequences

* Positive:
* Negative (the price we are paying):
* Risks and mitigations:
* Follow-up work (migrations, monitoring, documentation):

## Revisit triggers

<!-- Concrete, measurable conditions under which this decision should be reopened (for example "write QPS
sustained above 8k", "replication lag p99 above 5 s", "team size above 30"). -->

## Validation

<!-- How will we know this was right? Metric, test or review date. -->
