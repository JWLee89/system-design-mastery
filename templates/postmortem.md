# Postmortem: <Short, factual incident title>

<!--
Blameless postmortem. Write it within a few days while memory is fresh, in prose a stranger can follow.
Focus on systems and process, never on individuals ("the deploy pipeline allowed X", not "Alex forgot X").
Ask "why was this possible?" at least five times, until you reach something you can change.
For lab incidents (module exercises), the same template works: you are the on-call, the lab is production.
Include numbers and timestamps (UTC). Attach graphs or command output in the appendix.
-->

| Field | Value |
|---|---|
| Date of incident | YYYY-MM-DD |
| Duration | hh:mm (detection to full recovery) |
| Severity | SEV1 / SEV2 / SEV3 (define: for example SEV1 = user-visible outage of a core flow) |
| Author(s) | |
| Status | Draft / Reviewed / Actions complete |
| Module / lab (if an exercise) | |

## Summary

<!-- Three or four sentences: what broke, who/what was affected, how long, how it was fixed, and the root cause. -->

## Impact

<!-- Quantify. Users or requests affected, error rate, latency, data lost or delayed, SLO budget consumed,
revenue or other business effects. -->

| Metric | Normal | During incident | Peak |
|---|---|---|---|
| Error rate | | | |
| p99 latency | | | |
| Throughput | | | |
| Error budget consumed | | | |

## Timeline (UTC)

<!-- Include detection, escalation, key hypotheses (including wrong ones), actions, and recovery. Note gaps
in time: long gaps between steps are findings. -->

| Time | Event |
|---|---|
| hh:mm | Trigger (deploy, config change, traffic spike, failure injected) |
| hh:mm | First symptom appears |
| hh:mm | Detected by (alert / user report / dashboard) |
| hh:mm | Mitigation started |
| hh:mm | Service restored |
| hh:mm | Incident closed |

## Root cause

<!-- The mechanism, precisely. Distinguish: trigger (what started it), root causes (what made the system
vulnerable) and contributing factors (what made it worse or slower to fix). -->

### Five whys

1. Why did users see errors?
2. Why ...?
3. Why ...?
4. Why ...?
5. Why ...?

## Detection

<!-- How did we find out? Time to detect (TTD). Which alert fired or should have? What would have
shortened detection? -->

## Response and recovery

<!-- What worked, what did not. Time to mitigate (TTM) and time to recover (TTR). Was the runbook
available and correct? Were the right dashboards available? -->

## What went well

*
*

## What went poorly

*
*

## Where we got lucky

<!-- Things that limited the impact by chance, and would not be reliable next time. -->

## Action items

<!-- Each action: specific, owned, dated, and categorized. Prefer actions that remove the class of problem
(prevent), shorten detection (detect), or shrink impact (mitigate) over "be more careful". -->

| # | Action | Type (prevent / detect / mitigate / process) | Owner | Due | Status |
|---|---|---|---|---|---|
| 1 | | | | | |

## Lessons learned

<!-- General principles, one sentence each, that apply beyond this incident. Add the lesson to
PROGRESS.md's journal. -->

## Appendix

<!-- Graphs, logs, commands, queries used during diagnosis, configuration diffs, links. -->
