# Runbook: <Service or alert name>

<!--
A runbook is for a tired person at 3 a.m. who did not build the system. Make every step a command or a click.
Test it: run each procedure in a lab (or game day) and fix whatever was unclear.
One runbook per alert or per operational procedure. Link each alert to its runbook.
Keep it short; link to design docs for background.
-->

| Field | Value |
|---|---|
| Service / component | |
| Owner / on-call rotation | |
| Last tested | YYYY-MM-DD (by whom, in which environment) |
| Related alerts | |
| Related dashboards | |
| Escalation | Primary / secondary / manager / vendor contacts |

## 1. Overview

<!-- Two or three sentences: what the service does, what depends on it, what it depends on. Include the
architecture diagram (or link) and the SLOs. -->

| SLO | Target | Alert thresholds |
|---|---|---|
| Availability | | |
| Latency | | |

## 2. Quick triage

<!-- The first five minutes: confirm, scope, and stabilize. Order matters. -->

1. **Confirm the alert is real.** Open <dashboard link>. Check: error rate, p99 latency, saturation (CPU, memory, connections), queue depth.
2. **Scope it.** All users or some? One region, zone, tenant, endpoint, version?
3. **Check recent changes.** Deploys, config changes, feature flags, schema migrations, dependency incidents in the last 2 hours.
4. **Decide severity** using the table below and start the incident channel if SEV1/SEV2.
5. **Mitigate first, diagnose second** (rollback, failover, shed load, disable a feature) if impact is ongoing.

| Severity | Criteria | Response |
|---|---|---|
| SEV1 | Core flow down or data loss risk | Page immediately, incident commander |
| SEV2 | Major degradation | Respond within 15 minutes |
| SEV3 | Minor or contained | Next business day |

## 3. Symptoms and procedures

<!-- One block per known failure mode. Format: symptom, likely causes, diagnostic commands with expected
output, fix, verification, and rollback of the fix. -->

### 3.1 <Symptom, for example "High p99 latency with growing queue depth">

* **Alert / signal:**
* **Likely causes:** (1) ..., (2) ..., (3) ...
* **Diagnose:**

  ```sh
  # command, and what healthy vs unhealthy output looks like
  ```

* **Mitigate:**

  ```sh
  # exact commands
  ```

* **Verify recovery:** metric X returns below Y within Z minutes.
* **If this does not work:** escalate to ___ with the following information: ___.

### 3.2 <Symptom 2>

## 4. Common operations

| Operation | Command / steps | Risks and precautions | Verification |
|---|---|---|---|
| Restart service safely (drain first) | | | |
| Scale out / in | | | |
| Fail over database | | | |
| Roll back a release | | | |
| Disable a feature flag / enable degraded mode | | | |
| Drain a node | | | |
| Restore from backup | | | |
| Rotate secrets | | | |

## 5. Dependencies

| Dependency | What breaks if it is down | How to detect | Fallback / degraded mode | Contact |
|---|---|---|---|---|
| | | | | |

## 6. Recovery after an incident

<!-- Avoid secondary failures: thundering herd after recovery, cold caches, replication catch-up, backlog
draining, rate-limit resets. Say how to ramp traffic back (for example 10%, 50%, 100%) and what to watch. -->

## 7. Communication

<!-- Who to notify, status page text templates, update cadence (for example every 30 minutes for SEV1). -->

## 8. After the incident

* Write a postmortem using `templates/postmortem.md` within 3 business days.
* Update this runbook with anything that was missing or wrong.
* File follow-up actions and track to completion.

## Change log

| Date | Change | By |
|---|---|---|
| | | |
