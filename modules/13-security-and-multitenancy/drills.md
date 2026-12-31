# Module 13 drills: Security, privacy and multi-tenancy

Seventeen drills: password and login arithmetic, token costs, rate limiting and fairness, shuffle sharding, key management numbers, audit-chain sizing, RLS reasoning, GDPR deadlines, erasure sizing, DDoS arithmetic, threat classification and a first-hour incident plan. Work each one on paper first. Every number below was computed twice; a mismatch is usually a unit slip (bits versus bytes, per second versus per day, KiB versus KB). Where a figure depends on an assumption, the assumption is stated and you should change it and recompute.

---

## Drill 1: Why fast hashes fail

An attacker has a stolen table of **unsalted SHA-256** password hashes and a GPU doing 10^10 SHA-256 per second. (a) How long to exhaust all 8-character passwords over lowercase letters and digits (36 symbols)? (b) How long to try a 10^9-word dictionary of leaked passwords? (c) The site moves to a slow memory-hard hash that cuts the attacker's rate to 20,000 guesses per second (an assumption; measure your own configuration). Recompute (a) and (b). (d) Why does a per-user salt not change (a) per target but does change something else?

<details><summary>Answer</summary>

(a) `36^8 = 2,821,109,907,456` (2.82 x 10^12). At 10^10/s: `282 s` (4.7 minutes). (b) `10^9 / 10^10 = 0.1 s`. (c) At 2 x 10^4/s: (a) `2.82 x 10^12 / 2 x 10^4 = 1.41 x 10^8 s` = **4.5 years** for the full space (half that on average); (b) `10^9 / 2 x 10^4 = 50,000 s` = **13.9 hours**. A 10^4-fold slowdown moves a dictionary attack from instant to a working day, and that is for *one* target; real attackers target the weak passwords first. (d) A salt does not slow the attack on one user, but it forces separate work per user (no shared precomputation or rainbow tables, and identical passwords no longer reveal each other), so the cost of cracking *all* users is the sum, not the maximum.
</details>

---

## Drill 2: Login capacity and the hashing denial of service

A login takes 100 ms of one core (Argon2id, 19 MiB). The box has 8 cores. (a) Maximum sustainable logins per second. (b) Memory held at 64 concurrent hashes. (c) Legitimate load is 30 logins/s. An attacker sends 200/s of logins for random, nonexistent usernames; the service hashes a dummy value for unknown users (to avoid the timing oracle). Assuming fair FIFO scheduling, what fraction of legitimate logins are served? (d) Name three controls and the order in which they must be applied.

<details><summary>Answer</summary>

(a) `8 cores / 0.1 s = 80 logins/s`. (b) `64 x 19 MiB = 1,216 MiB`, about **1.2 GiB**. (c) Offered hash work is `(200 + 30) x 0.1 s = 23 core-seconds per second` against 8 cores: 2.9x overloaded. A fair queue serves each request with probability `80/230 = 34.8%`, so the legitimate users get `30 x 0.348 = 10.4` logins/s: **about 35%** are served, the rest time out, and the attacker never guessed a password. (d) (1) Rate limit **before** hashing (per-IP with IPv6 by /64, per-account, and a global login budget); (2) a bounded hashing worker pool with a short queue that sheds when full (so login cannot starve other endpoints); (3) the uniform error and dummy hash (to remove the oracle) only *after* (1) and (2) exist, since it is what made unknown-user requests expensive. Also: a separate login service so a flood cannot take down reads.
</details>

---

## Drill 3: What does authentication cost per request?

At 5,000 req/s compare (a) an opaque session looked up in Redis at 0.5 ms of caller CPU per lookup, (b) an HMAC-signed token verified at 5 microseconds, (c) an RSA-2048 verified token at 80 microseconds. How many cores of authentication work for each? What is the revocation latency of each, and which would you put at an internal service-to-service hop?

<details><summary>Answer</summary>

CPU: (a) `5,000 x 0.5 ms = 2.5` core-seconds per second (plus a network round trip each; the work is mostly I/O wait, so threads wait rather than burn all 2.5 cores). (b) `5,000 x 5 us = 0.025` cores. (c) `5,000 x 80 us = 0.4` cores. Revocation: (a) immediate (delete the row); (b) and (c) valid until `exp`, so bounded by the token lifetime (5-15 minutes in the hybrid design), unless you add a deny-list (which is state again). For service-to-service hops use short-lived signed tokens (asymmetric so verifiers cannot mint tokens, or HMAC only inside one trust domain), with the browser-facing edge holding the opaque session. All three are small next to a database call; the choice is about revocation, key custody and failure modes, not CPU.
</details>

---

## Drill 4: Token bucket admission

Plan `free`: rate 10 tokens/s, burst 20, cost 1 per request. A tenant offers a constant 100 req/s for 30 s, starting with a full bucket. (a) Requests admitted and rejected. (b) The `Retry-After` for a client that just got a 429 when the bucket is empty. (c) The same tenant now sends 5 requests that cost 20 tokens each (exports) at t = 0 from a full bucket. How many succeed, and when can the next one?

<details><summary>Answer</summary>

(a) Offered `100 x 30 = 3,000`. Admitted (continuous refill) `burst + rate x T = 20 + 10 x 30 = 320`; rejected `3,000 - 320 = 2,680` (89.3%). Admission is capped by the entitlement however hard the tenant pushes. (b) One token takes `1/10 = 100 ms` to refill, so `Retry-After` is 1 second if you round up to whole seconds (the HTTP header is in seconds) or 0.1 s if you expose milliseconds. (c) The bucket holds 20 tokens, so **one** export (cost 20) succeeds and the other four are rejected; the next can start when the bucket has 20 tokens again: `20 / 10 = 2 s` later. Charging by cost is how one export equals 20 reads without separate machinery.
</details>

---

## Drill 5: FIFO versus fair queuing

A worker pool processes 2,000 jobs/s. Tenant A enqueues 1,000,000 jobs at once; tenant B then enqueues one job. (a) Wait of B's job in a single FIFO. (b) Wait with per-tenant queues served round robin (2 active tenants), and with 100 active tenants. (c) What does weighted fair queuing add for plan tiers?

<details><summary>Answer</summary>

(a) `1,000,000 / 2,000 = 500 s`, 8.3 minutes behind someone else's backlog. (b) Round robin serves one job per active tenant per round: B's job is served within one round, roughly `active tenants / throughput`: `2 / 2000 = 1 ms` with 2 tenants, `100 / 2000 = 50 ms` with 100 active tenants. A is delayed only by its own backlog, and the scheduler is **work-conserving**: if B has nothing queued, A gets the full 2,000 jobs/s again (500 s for its million jobs); if both stay busy, each gets 1,000 jobs/s. (c) Weights give a tenant proportionally more slots per round (deficit round robin: a quantum per tenant per round, proportional to plan weight), so a `pro` tenant with weight 4 gets four times the share of a `free` tenant under contention while idle capacity is still redistributed (max-min fairness).
</details>

---

## Drill 6: Shuffle sharding

You have 8 workers and give each tenant a random subset of 2. (a) Number of distinct shards. (b) A poison tenant kills both of its workers: what fraction of other tenants lose **both** of theirs? (c) What fraction lose at least one? (d) Compare with 100 workers and 5 per tenant. (e) Compare with partitioning into 8 cells with no shuffling.

<details><summary>Answer</summary>

(a) `C(8,2) = 28`. (b) Another tenant is fully affected only if its shard equals the poison tenant's: `1/28 = 3.57%`. (c) A tenant keeps at least one healthy worker if its shard has none of the two dead workers: `C(6,2) / C(8,2) = 15/28`, so at least one lost: `1 - 15/28 = 13/28 = 46.4%`. Those tenants degrade but still have one healthy worker (clients retry onto it). (d) `C(100,5) = 75,287,520` shards, full-overlap probability `1.3 x 10^-8`. (e) With 8 isolated cells and tenants pinned to one cell, a poison tenant takes out its cell's tenants fully: `1/8 = 12.5%` of tenants, and the rest are unaffected. Shuffle sharding trades 12.5% complete outages for 3.6% complete and 46% partial ones; it shines when `N` and `k` are large.
</details>

---

## Drill 7: KMS call rates and nonce budgets

(a) 5,000 requests/s each needing a tenant DEK. Estimate KMS unwrap calls per second with no cache; with a 60 s per-tenant DEK cache and 2,000 active tenants; with a 300 s cache and 10,000 active tenants. (b) KMS latency is 10 ms: what is added to median request latency with no cache? (c) One AES-GCM key encrypts messages with random 96-bit nonces at 10,000 messages/s. How long until the NIST limit of 2^32 messages per key? What does a per-object DEK change?

<details><summary>Answer</summary>

(a) No cache: 5,000 calls/s (and you hit the provider's per-account quota, which is on the order of thousands per second). 60 s cache, 2,000 tenants: `2,000 / 60 = 33.3` unwraps/s at most. 300 s cache, 10,000 tenants: `10,000 / 300 = 33.3` unwraps/s. (b) Add the full round trip, about 10 ms (more at the tail), to every request that misses the cache; with the cache only the first request per tenant per TTL pays. (c) `2^32 / 10,000 = 429,497 s` = **4.97 days**; rotate the key before that (and the collision probability at the limit is about `2^64 / 2^97 = 2^-33` = 1.2 x 10^-10). With one DEK per object each key encrypts a single message, so the limit is irrelevant and the blast radius of a leaked DEK is one object. The cache TTL is the window in which a revoked grant or destroyed KEK still decrypts from memory.
</details>

---

## Drill 8: Rotation overlap

Access tokens live 15 minutes. Verifiers cache the key set (JWKS) for 5 minutes. Worst-case clock skew between services is 2 minutes. (a) Minimum overlap between "new key active for signing" and "old key removed from verification"? (b) What if the leak is real and you must rotate now? (c) A tenant KEK is rotated; what must the overlap cover, and why is no re-encryption of data needed?

<details><summary>Answer</summary>

(a) `max(token lifetime, cache TTL) + skew = max(15, 5) + 2 = 17 minutes`. Timeline: add `v2`, start signing with `v2`, wait for every verifier cache to refresh (up to 5 min) **and** for every token signed with `v1` to expire (15 min) plus skew, then retire `v1`. Retiring earlier makes in-flight tokens fail; retiring later lengthens exposure. (b) The emergency path: remove `v1` from verification immediately, accept that **every** session dies, force re-authentication; the outage is a choice you document in advance (README 13.4: T+15 minutes). (c) For a KEK, old wrapped DEKs reference the *old KEK version*, so the old version must stay available for unwrap until every DEK has been re-wrapped (cheap: small wrapped keys, no data re-encryption); the overlap lasts until the re-wrap job completes and the DEK caches (TTL) have expired.
</details>

---

## Drill 9: Audit log sizing

1,000,000 users each perform 20 audited actions per day; an event is 300 bytes. (a) Average and 3x-peak events per second. (b) Storage per day and per year. (c) A single hash chain serialized by a lock handles about 6,000 inserts/s (lab 9, hardware-dependent): utilization at peak? (d) Full-chain verification scans 200,000 rows/s: time to verify one year of events. (e) What do you do about (d)?

<details><summary>Answer</summary>

(a) `1,000,000 x 20 = 20,000,000` events/day; `20,000,000 / 86,400 = 231.5` events/s average; **694/s** at 3x peak. (b) `20,000,000 x 300 B = 6.0 GB/day`; `x 365 = 2.19 TB/year` (before indexes and replication). (c) `694 / 6,000 = 11.6%` of the lock-bound ceiling: one global chain is fine at this scale; at 10x it is not, so shard the chain by tenant (a lock per tenant) to restore parallelism. (d) A year is `20,000,000 x 365 = 7.3 x 10^9` events; `7.3 x 10^9 / 200,000 = 36,500 s` = **10.1 hours**. (e) Verify incrementally: periodic **checkpoints** (a signed or anchored hash every N events or every minute), then verification starts from the last trusted checkpoint, plus a full-chain verify as a periodic background job. Anchor the latest hash externally so that tail truncation is detected, which the chain itself cannot do.
</details>

---

## Drill 10: Predict the result (RLS and pooling)

Setup: table `projects(tenant_id uuid, name text)` with RLS forced and the policy `tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid`. The application role is not a superuser. PgBouncer is in **transaction pooling** mode with one server connection shared by all clients. Predict the output of each step (`A` and `B` stand for the tenants' UUIDs).

1. Client X: `BEGIN; SET LOCAL app.tenant_id = 'A'; SELECT count(*) FROM projects; COMMIT;` (tenant A has 10 rows)
2. Client Y: `SELECT count(*) FROM projects;`
3. Client X: `SET app.tenant_id = 'A';` (no transaction, session-level)
4. Client Y: `SELECT count(*) FROM projects;`
5. Client Y: `BEGIN; SET LOCAL app.tenant_id = 'B'; SELECT count(*) FROM projects; COMMIT;` (tenant B has 7 rows)
6. Client Y: `SELECT current_setting('app.tenant_id', true);`

<details><summary>Answer</summary>

1. **10**. 2. **0**: after the `SET LOCAL` transaction ended the setting reverted to empty, `NULLIF` makes it NULL, and the policy matches nothing (fail closed). 3. Succeeds; the setting is now attached to the *server connection*. 4. **10**: client Y, who never identified as tenant A, reads A's rows (the cross-tenant leak that only appears with a shared server connection). 5. **7**: `SET LOCAL` overrides inside the transaction. 6. **'A'**: the transaction-local change ended at `COMMIT`, which restores the previous *session* value, A's leaked one. The leak persists until something resets the connection (`DISCARD ALL` via the pooler's `server_reset_query` does not run in transaction mode by default, because transaction pooling assumes no session state). Rule: never use session-level state under transaction pooling; always `SET LOCAL` inside the transaction.
</details>

---

## Drill 11: Regulatory clocks and penalties

(a) You become aware of a personal-data breach on Friday at 18:00 UTC. Deadline to notify the supervisory authority under GDPR (where feasible)? (b) A data-subject access request arrives on January 15. Default response deadline? (c) Maximum fine for the most serious infringements for a company with turnover of EUR 300 million, and for EUR 2 billion? (d) Your tenant is a controller and you are a processor: who notifies the regulator, and what do you owe the tenant?

<details><summary>Answer</summary>

(a) 72 hours from awareness: **Monday 18:00 UTC**. The clock starts at *awareness*, so detection and an incident runbook with legal contacts matter more than the drafting. (b) One month: **February 15** (extendable by two further months for complex or numerous requests, with notice to the requester). (c) The higher of EUR 20 million or 4% of worldwide annual turnover: `4% x 300M = EUR 12M`, so the cap is **EUR 20M**; `4% x 2,000M = EUR 80M`, so **EUR 80M**. (d) The controller notifies the regulator (when required); the processor must notify the controller **without undue delay** after becoming aware (Art. 33(2)), which in practice means your contracts specify hours, not days. This is engineering context, not legal advice.
</details>

---

## Drill 12: Sizing crypto-shredding

A multi-tenant event platform has 5 million data subjects. Each subject has a per-subject DEK stored wrapped (about 100 bytes with overhead) in a normal table, wrapped by one KEK per tenant. (a) Table size for the wrapped keys. (b) A subject asks for erasure: how many writes, and does the cost depend on the size of the event log? (c) How many KMS keys exist, and why not one KMS key per subject? (d) What does erasure *not* cover?

<details><summary>Answer</summary>

(a) `5,000,000 x 100 B = 500 MB` (about 0.5 GB, plus index): fits in memory. (b) One row delete (the wrapped DEK), one ledger insert, plus the deletes of the subject's rows in mutable stores: constant work independent of the event-log size, and it also covers every backup copy of the events because they are now unreadable. (c) One KEK per tenant (thousands, not millions); per-subject KMS keys would multiply KMS cost, quotas and key-management overhead by 1,000x for no extra isolation: the wrapped-DEK table gives per-subject shredding with a handful of KEKs. (d) Plaintext copies of the data elsewhere (caches, search indexes, warehouses, logs written before encryption was introduced, exports sent to customers, third-party processors), and any data that was never encrypted under the subject key: hence the data map and the scan-every-table regression test of lab 7. The erasure ledger must be replayed on restore (a backup restores the wrapped key row).
</details>

---

## Drill 13: DDoS arithmetic

(a) A search request costs 5 ms CPU; the origin has 16 cores. Capacity? (b) 10,000 bots each send 1 req/s: offered load and why per-IP limits fail. (c) Anonymous pages are cacheable for 1 second at the edge; 50 distinct URLs are hot. Origin load from the botnet if the bots request those URLs; and if each bot appends a random query string? (d) A reflection attack uses a 50-byte spoofed DNS query that triggers a 3,000-byte response. Amplification factor, and the bandwidth arriving at the victim if the attacker spoofs 1 Gbps of queries?

<details><summary>Answer</summary>

(a) `16 / 0.005 = 3,200 req/s`. (b) `10,000 x 1 = 10,000 req/s`, 3.1x capacity; every source is far under any sane per-IP limit (1 req/s), so per-IP limits do nothing; shed by priority, cache, challenge at the edge. (c) With a 1-second micro-cache each of 50 URLs is fetched from the origin at most once per second: **50 req/s** at the origin (1.6% of capacity), regardless of the 10,000 req/s offered. With a random query string per request, every request is a distinct cache key and goes through: **10,000 req/s**; the defense is to normalize or ignore unknown query parameters in the cache key. (d) `3,000 / 50 = 60x`; 1 Gbps of spoofed queries becomes about **60 Gbps** at the victim (real amplification vectors such as memcached are in the tens of thousands, which is why you absorb at an edge with more capacity than any single attacker and why BCP 38 source-address filtering matters).
</details>

---

## Drill 14: Classify the threat

Assign a STRIDE letter (and the violated property) to each, and name one mitigation: (a) a client edits `price_cents` in the request body; (b) an administrator denies deleting a tenant and there is no log; (c) a stack trace with a SQL fragment appears in a 500 body; (d) one tenant's export starves the worker pool; (e) a forged webhook claims a payment succeeded; (f) mass assignment sets `role=admin`; (g) a replayed valid signed message credits an account twice.

<details><summary>Answer</summary>

(a) **T**ampering (integrity): never trust client-supplied prices; compute server-side. (b) **R**epudiation (non-repudiation): tamper-evident audit log with actor and request id. (c) **I**nformation disclosure (confidentiality): error hygiene with a correlation id only. (d) **D**enial of service (availability): per-tenant concurrency limits, cost-aware limiter, fair queues. (e) **S**poofing (authentication): signed webhooks, constant-time verification, timestamp. (f) **E**levation of privilege (authorization): explicit input allow-list; separate privileged endpoints. (g) **S**poofing/**T**ampering at the protocol level (replay): signed timestamp plus event-id deduplication, idempotency keys. Replay is not its own STRIDE letter; place it where it breaks an invariant (here: integrity of the ledger) and say so.
</details>

---

## Drill 15: Entropy of passwords

(a) A passphrase of 4 words drawn at random from a 7,776-word list (Diceware): combinations and bits. (b) An 8-character random password over 94 printable ASCII symbols: combinations and bits. (c) Expected time to find each at 20,000 guesses/s (average is half the space). (d) What do these numbers say about composition rules versus length, and what does NIST SP 800-63B recommend?

<details><summary>Answer</summary>

(a) `7,776^4 = 3.66 x 10^15`, `log2 = 51.7` bits. (b) `94^8 = 6.10 x 10^15`, `log2 = 52.4` bits. (c) Average half the space at 2 x 10^4/s: (a) `3.66 x 10^15 / 2 / 2 x 10^4 = 9.1 x 10^10 s` = **2,900 years**; (b) about 4,800 years. They are equivalent to within 1 bit, but the passphrase is vastly easier for a human to remember. (d) Length and randomness beat composition rules; *human-chosen* "complex" passwords have far less entropy than random ones. NIST 800-63B favors length (at least 8, accept at least 64), no forced periodic rotation and no composition rules, rejection of breached and common passwords (check against a list; the HIBP range API does this with k-anonymity), and rate limiting. The 2,900-year figure assumes the attacker must search the whole space with a slow hash; against a fast unsalted hash at 10^10/s the passphrase falls in `3.66 x 10^15 / 2 / 10^10 = 1.8 x 10^5 s` = 2.1 days.
</details>

---

## Drill 16: Schema per tenant at scale

10,000 tenants, 50 tables each, 2 indexes per table. (a) Relations in the catalog. (b) Why does this hurt `pg_dump`, autovacuum and planning? (c) Which tenancy model for (i) 100,000 tiny self-serve tenants, (ii) 300 mid-size tenants wanting per-tenant customization, (iii) 20 regulated enterprises with residency requirements?

<details><summary>Answer</summary>

(a) Tables `10,000 x 50 = 500,000`; indexes `x 2 = 1,000,000`; relations about **1.5 million** (plus toast tables and sequences). (b) Catalog bloat makes `pg_dump`, schema migrations (N migrations, partial failure states), catalog caches, autovacuum worker scheduling and connection start-up slow; migrations become fleet operations. Treat the exact breakpoints as approximate and test at your scale. (c) (i) **Pool** with RLS: the marginal cost of a tenant is a row; guardrails are quotas and per-tenant limits. (ii) **Schema or database per tenant** (hundreds is manageable) when customization or per-tenant backup/restore matters. (iii) **Silo** (a stack or cell per tenant, in-region) with the tenant-to-cell mapping in a routing table. Real products mix tiers, which is why the mapping must be data.
</details>

---

## Drill 17: The first hour of "I can see another customer's data"

A customer reports seeing another tenant's invoices. Write the first-hour plan with a time budget: what you do at T+0, T+15, T+30, T+60, and what you must **not** do. Then list the three most likely root causes in a pooled-database SaaS and how each shows in evidence.

<details><summary>Answer</summary>

Plan. **T+0 (declare, 5 min):** incident commander, scribe, comms; do not dismiss it as user error; preserve evidence (request ids, token, screenshots, current config); start the 72-hour clock at *awareness* if personal data was exposed. **T+15 (contain):** reduce the blast radius with the fastest safe lever: a feature flag turning off the endpoint or the new code path, revoking the sessions involved, or taking the suspect endpoint read-only; do not restart blindly (it destroys connection and cache state you need). **T+30 (scope):** from the audit log, query every access by the reported request and by the same code path: which tenants and objects were exposed, for how long, to whom; per-tenant keys and tenant-scoped audit logs make the answer "tenants A and B, these tables" rather than "unknown". **T+60:** decide notifications (customers, regulator, legal), start the root-cause analysis, and agree the fix and its test; write the timeline. **Do not:** delete logs, "fix and move on" without scoping, or announce a cause before the evidence.

Likely causes: (1) a missing tenant predicate or an unscoped query in a new endpoint (evidence: the audit shows object ids whose tenant differs from the token's tenant; the isolation test suite had no case for that route). (2) Session state leaking through a connection pool in transaction mode (evidence: the wrong `app.tenant_id` visible on the connection, intermittent and load-correlated, not reproducible with one connection). (3) A shared cache key or CDN cache without tenant or `Vary` (evidence: cache keys lacking a tenant prefix; hits with another tenant's `ETag` or content; a stale response served after authentication). Background jobs running with a service identity and no tenant scope are a fourth.
</details>
