# Module 13 project: A multi-tenant SaaS control plane with provable isolation

Time: 5-7 sessions of 2-3 hours, after labs 1-6 (labs 7-10 feed the privacy, audit and abuse requirements). You will build the **control plane** of a B2B SaaS: tenants, users, API keys, plans and quotas, per-tenant encryption keys, an audit log, and the offboarding state machine, plus a small data-plane resource whose isolation you must prove. The point is not the CRUD; it is that every property below is *tested*, including the adversarial ones, and that you can hand a skeptical reviewer a threat model, an isolation test suite and a red-team log.

The deliverable is a repository plus a design document (`templates/design-doc.md`). **Any language and datastore that can run locally is allowed**; the acceptance tests use HTTP, SQL, shell and `sdm`. PostgreSQL 16 from `infra/compose/postgres.yml` is assumed in the examples (RLS requirements assume Postgres; if you choose another store, state the equivalent mechanism and test it).

## 1. Scenario

You are the platform team of **Meridian**, a document-collaboration SaaS. It has 10,000 customer organizations (tenants) today, heavily skewed: a handful of enterprise tenants with tens of thousands of users, thousands of free-tier tenants with a few. A customer security review is next month, the first enterprise customer demands per-tenant encryption keys and an audit export, and last week a free-tier tenant's script took down document search for everyone. Your job: the control plane and the isolation guarantees, built so the secure path is the default path.

## 2. System under test: the control-plane API

All JSON over HTTP. Error bodies never include stack traces, SQL or internal ids; they include a correlation id.

| Endpoint | Caller | Behavior |
|---|---|---|
| `POST /v1/tenants` | platform admin | Create tenant `{slug, plan, home_region}`; returns tenant id and a one-time owner invite. Also creates the tenant's KEK. |
| `POST /v1/auth/login` | anyone | `{tenant, email, password}` returns short-lived access token (<= 15 min) and a rotating refresh token. |
| `POST /v1/auth/refresh` | refresh token | Rotates; presenting a **used** refresh token revokes the whole family. |
| `POST /v1/api-keys`, `DELETE /v1/api-keys/{id}` | tenant admin | Key format `mk_live_<key_id>_<secret>` (>= 256-bit secret), shown once, scoped (`projects:read`, `projects:write`, ...), expiry optional; up to 2 active keys per name for rotation. |
| `GET/POST /v1/projects`, `GET/PATCH/DELETE /v1/projects/{id}` | tenant members by role | The data-plane resource. `{name, description, labels}`. Ids are random (UUIDv4/v7). |
| `POST /v1/projects/{id}/documents`, `GET .../documents/{doc}` | tenant members | Document body stored **encrypted** under a per-document DEK wrapped by the tenant KEK. |
| `GET /v1/usage` | tenant admin | Current usage and plan limits. |
| `GET /v1/audit?from=&to=&actor=&action=` | tenant admin | The tenant's own audit events only; paginated; never another tenant's. |
| `GET /v1/tenants/{id}/export` | tenant owner | Expensive data export (cost-limited). |
| `POST /v1/tenants/{id}/suspend`, `DELETE /v1/tenants/{id}` | platform admin / tenant owner | Offboarding state machine (R25). |
| `POST /v1/webhooks/billing` | payment provider | HMAC-signed, timestamped, deduplicated by event id. |
| `GET /healthz`, `GET /metrics` | internal | Liveness; Prometheus text format with **bounded** per-tenant labels (R30). |

Plans: `free` (10 req/s, burst 20, 1 GB storage, 1 concurrent export), `pro` (100 req/s, burst 200, 100 GB, 4 concurrent exports), `enterprise` (1,000 req/s, burst 2,000, dedicated KEK, optional dedicated database).

## 3. Requirements

### Tenancy, authentication

| ID | Requirement |
|---|---|
| R1 | Every tenant-owned table has `tenant_id NOT NULL` with a foreign key to `tenants`; the tenant-to-resource mapping (region, shard, KEK id) is **data** in a routing table, not code. |
| R2 | Tenant identity is established **before** authentication (slug, subdomain or tenant field) and again from the token afterward; a mismatch is a 401. The tenant never comes from a request body or a client-controlled header on authenticated calls. |
| R3 | Passwords hashed with Argon2id (>= m=19 MiB, t=2, p=1) or scrypt/bcrypt at documented parameters, PHC-encoded, upgrade-on-login; unknown users cost the same as known ones; the hashing pool is bounded and rate limits apply **before** hashing. |
| R4 | Access tokens live <= 15 min, are signed with an algorithm fixed by configuration (never read from the token), carry `iss`, `aud`, `exp`, `sub`, `tenant`, and are verified signature-first. Keys have ids and rotate with an overlap window (R22). |
| R5 | Refresh tokens rotate on every use with reuse detection (family revocation) and are stored hashed. |
| R6 | API keys: random >= 256 bits, recognizable prefix, stored as a hash only, compared in constant time, looked up by `key_id`, shown once, per-key scopes, `last_used_at`, revocable, two active per name. |

### Authorization and isolation

| ID | Requirement |
|---|---|
| R7 | Authorization is deny-by-default: an endpoint without a declared policy returns 403/404 in tests (a test enumerates the router and fails if any route lacks a policy annotation). |
| R8 | Roles `owner`, `admin`, `member`, `viewer` plus API-key scopes; a role matrix is documented and tested. Role changes take effect within the token lifetime (state the bound). |
| R9 | **Structural isolation in the application**: repository functions cannot be called without a tenant scope obtained from an authenticated principal (a typed scope, middleware-injected context, or equivalent), so an unscoped read is not representable. |
| R10 | **Structural isolation in the database**: row-level security (or the equivalent) on every tenant table, `FORCE`d, enforced by a non-superuser application role without `BYPASSRLS`; the tenant is set with a transaction-scoped setting (`SET LOCAL`), never a session-level one, and an unset tenant yields **zero rows**, not an error that varies by connection history. |
| R11 | "Not yours" and "does not exist" are indistinguishable (status, body shape and, approximately, timing). |
| R12 | Cache keys, queue topics, object-store paths and search filters are all tenant-namespaced; background jobs carry tenant context and re-establish scope (and the RLS setting) when they run. |
| R13 | Mass assignment is impossible: request DTOs are explicit allow-lists; `tenant_id`, `role`, `plan` and `status` can only be changed by their own privileged endpoints. |

### Quotas, abuse and noisy neighbors

| ID | Requirement |
|---|---|
| R14 | Per-tenant token-bucket rate limits by plan (section 2) enforced at the edge of the service, atomically (no check-then-increment race), with `429` and `Retry-After`; **limits are applied before expensive work** (hashing, DB, export). |
| R15 | Per-tenant concurrency limits (bulkhead) so one tenant cannot hold more than a configured number of workers/connections; expensive endpoints are charged by cost (an export costs 100 tokens). |
| R16 | Quota enforcement for storage and counts (business entitlements) with a distinct error from rate limits; quota state is eventually consistent but may over-admit by at most a stated bound. |
| R17 | Async work (exports, document processing) uses **per-tenant fair queuing** (round-robin or deficit round robin): a tenant that enqueues 100,000 jobs does not delay a tenant that enqueues 10 by more than a stated bound. |
| R18 | Login and password reset are protected against credential stuffing and enumeration: per-account and per-IP limits (IPv6 by /64), uniform responses and timing, breached-password rejection (a local deny-list file is enough). |

### Audit, encryption, privacy

| ID | Requirement |
|---|---|
| R19 | **Audit log**: every authentication event, every mutating request and every *denied* request writes an append-only, hash-chained event (who including on-behalf-of, what, resource, outcome, time, request id, source), written in the same transaction as the action (or via a transactional outbox with proof of no loss). No secrets or full PII payloads. Events are tenant-scoped; `GET /v1/audit` can never return another tenant's events. |
| R20 | The audit chain has a `verify` operation and an **external anchor** (last hash and count written outside the database trust domain at least every minute in the project; state what production would use); verification detects edit, delete and tail truncation. |
| R21 | Document bodies are encrypted with a per-document DEK (AEAD) wrapped by a **per-tenant KEK** with an encryption context bound to the tenant id; DEKs are cached with a bounded TTL; the KMS boundary (whatever you implement) never exposes key material to the application role. Algorithm id and key version are stored with every ciphertext. |
| R22 | Rotation: signing keys (R4) and tenant KEKs rotate with dual-key overlap and **zero failed verifications or decryptions** during a rotation under load; the overlap rule is `max(token lifetime, cache TTL) + clock skew`; an emergency rotation path (immediate) is documented and tested. |
| R23 | Secrets: none in source control or images (a scan runs in CI/test), per-environment, rotated; the app uses short-lived or fetched secrets where the platform allows; no secret ever appears in logs (a test greps logs for the planted secrets). |
| R24 | Data classification is in the schema (column comments or a catalog table) for every column; PII is minimized; logs and metrics contain no PII beyond opaque ids. |
| R25 | Offboarding is a state machine `active -> suspended -> pending_deletion (grace 30 d, reversible) -> deleting -> deleted` with every transition audited; `deleting` fans out to DB rows, cache, object store, queues, search and (modeled) third-party processors, idempotently and resumably; the tenant KEK is destroyed (crypto-shredding) so backups are unreadable; an **erasure ledger** is replayed on every restore. |
| R26 | Data-subject requests: `export` and `erase` for a single user across all stores, completed in one scripted run, with a completion report. |

### Threat model and operations

| ID | Requirement |
|---|---|
| R27 | A written threat model: DFD with trust boundaries, assets, adversaries (including a **malicious authenticated tenant**), STRIDE table with >= 30 candidate threats, top-12 ranked with decision (mitigate/eliminate/transfer/accept) and, for each mitigation, the **test id** that validates it. |
| R28 | Security headers and cookie hygiene where a browser surface exists (HSTS, `HttpOnly; Secure; SameSite`, CSRF defense for cookie-authenticated calls); verbose errors disabled; request size, header size and timeout limits on the server. |
| R29 | Supply chain basics: pinned dependencies with a lockfile, a dependency list (SBOM-style) committed, a documented patch SLA, a container or process running as non-root with a read-only root filesystem (or the equivalent for your runtime). |
| R30 | Per-tenant observability **within a cardinality budget**: request rate, error ratio and latency by tenant for the top 20 tenants individually and an `other` bucket for the rest (<= 500 series for the control plane), plus a dashboard to find a noisy neighbor in under 60 seconds. |
| R31 | A red-team log (section 8) with every attack attempted, the result, and the fix or written risk acceptance. |

## 4. Load profile (all with `sdm`, explicit seeds)

Seed tenants and users, then drive per-tenant traffic with per-tenant credentials.

```sh
# 10,000 tenants worth of users; plan mix 90/9/1 comes from the generator. Seed 1301.
sdm gen users --count 1000000 --seed 1301 --format csv --out $W/users.csv
sdm gen users --count 100000  --seed 1301 --format sql --table users_seed --out $W/users_seed.sql    # smaller set for quick runs

# Quiet tenant: steady 20 req/s of mixed reads. Noisy tenant: 500 req/s of expensive exports. Same token style, different keys.
sdm load http --url http://127.0.0.1:8200/v1/projects --header "Authorization: Bearer $QUIET" --rps 20 --duration 60s --warmup 5s --report text
sdm load http --url http://127.0.0.1:8200/v1/tenants/$NOISY_ID/export --header "Authorization: Bearer $NOISY" --rps 500 --duration 60s --timeout 5s --concurrency 1024 --report text

# Credential stuffing: constant wrong-password body, 200 req/s from one source, then compare legit login latency.
sdm load http --url http://127.0.0.1:8200/v1/auth/login --method POST --body-file $W/bad_login.json --header "Content-Type: application/json" --rps 200 --duration 30s --report text
```

| Scenario | Offered load | What must hold |
|---|---|---|
| Steady state | 1,000 req/s across the top 20 tenants, Zipf skew | p99 <= 150 ms, 0 cross-tenant reads |
| Noisy neighbor | One free tenant at 500 req/s while a pro tenant uses 50 req/s | Pro tenant p99 <= 1.5x its baseline; noisy tenant capped near `burst + rate x t` (free: `20 + 10 x 60 = 620` admitted of 30,000 offered in 60 s) |
| Credential stuffing | 200 login attempts/s at random accounts | Legitimate reads unaffected (p99 <= 2x baseline); attempts refused with 429 before hashing after the per-IP budget |
| Rotation under load | 300 req/s steady while rotating the signing key and a tenant KEK | 0 failed verifications or decryptions |
| Offboarding | Delete a tenant with 100,000 documents while others run | Others' p99 <= 1.5x baseline; deletion resumable after a kill |

## 5. SLOs and security objectives

| Objective | Target | Measured by |
|---|---|---|
| Control-plane availability | 99.9% of non-429 requests succeed over 30 days (budget 43.2 min) | request metrics (module 12) |
| Cross-tenant data exposure | **0** successful cross-tenant reads/writes across the whole isolation matrix, every build | isolation suite (A1) |
| Audit completeness | 100% of mutating and denied requests have an audit event; chain verifies; anchor matches | A6 |
| Noisy-neighbor protection | quiet tenant p99 <= 1.5x alone | A5 |
| Rotation | 0 failed verifications/decryptions during rotation | A8 |
| Erasure | tenant deleted and unreadable within the SLA you state (grace + fan-out); restore replays ledger | A9 |
| Login capacity | stated logins/s at stated hash cost; flood does not degrade other endpoints beyond 2x p99 | A4, A5 |
| Time to scope a breach | for a simulated key compromise, list the affected tenants and tables within 30 minutes from audit data | game exercise (section 8) |

## 6. Milestones

| # | Milestone | Done when |
|---|---|---|
| M1 | Threat model and design first (R27 skeleton, R1, R24) | DFD, assets, adversaries, >= 30 STRIDE threats, schema with tenant columns and data classification; reviewed by someone else or by you after a day |
| M2 | Identity (R2-R6, R18) | Login, refresh with reuse detection, API keys; A2 and A4 pass; Argon2id/scrypt parameters justified from your own measurements (lab 3) |
| M3 | Isolation (R7-R13) | A1 matrix is green; `pg_roles` and `relrowsecurity` checks pass; unset tenant returns 0 rows; the pooler test (lab 5 task 6) is part of the suite |
| M4 | Abuse and fairness (R14-R17) | A5 passes with your numbers; per-tenant fair queue demonstrated with 100,000 queued jobs from one tenant |
| M5 | Audit and encryption (R19-R23) | A6, A7, A8 pass; tail-truncation detected via anchor; rotation under load with zero failures |
| M6 | Lifecycle and privacy (R25-R26) | A9 passes: delete a tenant, kill the process mid-delete, resume, confirm; restore an old backup and replay the ledger |
| M7 | Operations and red team (R28-R31) | A10-A12 pass; red-team log complete; design doc complete |

## 7. Acceptance tests

Write these as `tests/acceptance.sh` plus language-native unit tests; the commands show the intent. `$A` is your base URL; helper functions `tok TENANT USER PASS` return tokens as in the labs.

```sh
# A1  Isolation matrix (R7-R13): every resource endpoint x every verb x (own tenant, other tenant)
for ep in projects documents audit usage; do for verb in GET PATCH DELETE; do
  code=$(curl -s -o /dev/null -w '%{http_code}' -X $verb "$A/v1/$ep/$ID_OF_TENANT_A_OBJECT" -H "Authorization: Bearer $TOKEN_B")
  [ "$code" = 404 ] || echo "FAIL $verb /v1/$ep -> $code (want 404)"
done; done                                         # no FAIL lines; same body bytes as a truly missing id: diff <(curl missing) <(curl other-tenant)
curl -s -XPATCH $A/v1/projects/$P -H "Authorization: Bearer $TOKEN_A" -d '{"tenant_id":"'$TENANT_B'","plan":"enterprise"}' | jq -e '.tenant_id == null and .plan == null' >/dev/null   # mass assignment ignored/rejected

# A2  Database enforcement (R10)
psql ... -Atc "SELECT rolname FROM pg_roles WHERE rolname='app_rw' AND (rolsuper OR rolbypassrls)"            # empty
psql ... -Atc "SELECT c.relname FROM pg_class c JOIN pg_attribute a ON a.attrelid=c.oid AND a.attname='tenant_id' WHERE c.relkind='r' AND NOT c.relrowsecurity"   # empty (every tenant table has RLS)
psql ... -Atc "SELECT relname FROM pg_class WHERE relkind='r' AND relrowsecurity AND NOT relforcerowsecurity AND relnamespace='public'::regnamespace"           # empty (FORCE on)
# unset tenant -> 0 rows, on a connection that previously used SET LOCAL:
psql ... -c "BEGIN; SET LOCAL app.tenant_id='$TA'; COMMIT; SELECT count(*) FROM projects;"                  # 0
# pooler leak test: two clients through a pool of ONE server connection (lab 5)                              # B sees 0 rows and the default role

# A3  Authentication hardening (R3-R6)
# alg: none and algorithm confusion rejected; tampered claims rejected; expired rejected; wrong audience rejected (each -> 401)
# refresh reuse: use token R1 -> R2 issued; use R1 again -> 401 and R2 is now also invalid
# API key: 'mk_live_<id>_<secret>' accepted once created; DB holds only a 32-byte hash:
psql ... -Atc "SELECT length(secret_hash) FROM api_keys LIMIT 1"                                           # 32 (SHA-256), no column holds the secret
grep -R "mk_live_" $W/app.log | head                                                                        # no output: secrets are never logged

# A4  Credential stuffing and hashing capacity (R3, R18)
sdm load http --url $A/v1/auth/login --method POST --body-file $W/bad_login.json --header "Content-Type: application/json" --rps 200 --duration 30s --report text   # 429s after the per-IP budget
# legit read client at 20 req/s concurrently: p99 <= 2x baseline; compare unknown vs known user latency: within 20% of each other

# A5  Noisy neighbor (R14, R15): quiet vs noisy tenants (section 4); admitted for the noisy free tenant <= 20 + 10*60 + tolerance(5%)
# Expected: quiet p99 <= 1.5x alone; noisy admitted ~620 +-5%, the rest 429 with Retry-After

# A6  Audit (R19, R20)
curl -s "$A/v1/audit?action=login.denied" -H "Authorization: Bearer $TOKEN_A" | jq 'length > 0'              # denied attempts are recorded
curl -s "$A/v1/audit" -H "Authorization: Bearer $TOKEN_A" | jq -e '[.[] | select(.tenant_id != "'$TENANT_A'")] | length == 0'   # never another tenant's
./verify-audit && echo chain ok                                                                              # verifies chain and compares with the anchor
# tamper test: disable the immutability trigger as superuser, edit row N, run verify -> reports N; delete last 50 rows -> anchor mismatch

# A7  Encryption (R21)
psql ... -Atc "SELECT count(*) FROM documents WHERE position('SECRET-MARKER' in convert_from(body_ciphertext,'LATIN1')) > 0"   # 0 (store a planted marker, search the raw column)
# cross-tenant ciphertext swap: copy tenant A's document row (ciphertext + wrapped DEK) into tenant B's id -> read fails (context mismatch)
# app DB role cannot read key material:  psql -U app_rw -c 'SELECT * FROM kms.keks'  -> permission denied

# A8  Rotation under load (R22)
sdm load http --url $A/v1/projects --header "Authorization: Bearer $TOKEN" --rps 300 --duration 120s --report json --out $W/rot.jsonl &
# at t=30s rotate the signing key (add v2, wait overlap, retire v1); at t=60s rotate a tenant KEK and re-wrap
wait; jq -s '[.[] | select(.status >= 400)] | length' $W/rot.jsonl                                           # 0 non-2xx caused by rotation

# A9  Offboarding and erasure (R25, R26)
curl -s -XDELETE $A/v1/tenants/$T -H "Authorization: Bearer $OWNER"                                         # -> pending_deletion
# advance the clock / call the admin 'expire grace' hook; kill -9 the deleter mid-fan-out; restart; it resumes and completes (idempotent)
# after deletion: every store returns 0 rows for the tenant; KEK status 'destroyed'; old backup restored in a scratch DB, ledger replayed -> 0 rows

# A10 Secrets and supply chain (R23, R29)
grep -R -E "(AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY-----|password *= *['\"][^'\"]+)" . --exclude-dir=.git --exclude-dir=tests || echo "no secrets"   # no secrets (and planted canary secrets only in tests/)
test -f lockfile-or-equivalent && test -f SBOM.txt && echo "pinned + inventory present"

# A11 Observability cardinality (R30)
curl -s $A/metrics | grep -c '^http_requests_total'                                                         # <= 500 total series for the control plane

# A12 Threat model linkage (R27)
awk -F'|' '/^\| T[0-9]+/ {print $NF}' threat-model.md | grep -c 'TEST-'                                    # every top-12 threat row references a TEST-id; each id exists in tests/
```

## 8. The red-team checklist and exercises

Run each attack against your own system and log the result (attack, command, observed, fix or accepted risk, test id).

| # | Attack | Command / approach | Pass means |
|---|---|---|---|
| 1 | Cross-tenant read by id in every endpoint, with body and query-string tenant overrides | Matrix in A1; also `X-Tenant-Id`, `?tenant_id=` | Always 404 |
| 2 | Pooler leak (session-level setting) | Pool of one server connection; client A sets tenant; client B queries | B gets zero rows |
| 3 | Missing RLS on a newly created table | Add a table with `tenant_id`, run A2 | Check fails the build |
| 4 | SSRF via any URL-accepting field (webhooks, import) | Point at the metadata stand-in, loopback, decimal and short IPs, a redirector | Refused; egress policy documented |
| 5 | Token forgery and downgrade | `alg: none`, HS/RS confusion, `kid` pointing at attacker URL, wrong `aud`/`iss`, expired | All 401 |
| 6 | Refresh-token theft and reuse | Replay an old refresh token | Family revoked |
| 7 | API key brute force and timing | Lookup by id; compare uniform latency for valid id/wrong secret versus unknown id | No distinguishable difference; rate limited |
| 8 | Rate-limit bypass | Rotating `X-Forwarded-For`; IPv6 /64; case variants of the username; `/v1` versus trailing slash; 100 concurrent requests at count 9 of 10 | Still limited; atomic |
| 9 | Noisy neighbor with compliant rate but slow requests | 20 req/s of the heaviest endpoint | Concurrency/cost limits hold |
| 10 | Audit tamper and truncate | Lab 9 tamper script | Detected by verify and anchor |
| 11 | Webhook replay and stale timestamp | Replay a signed billing event | 409 / 400 |
| 12 | Crypto confusion | Swap wrapped DEK and ciphertext between tenants; reuse of a DEK | Read fails; DEK per object |
| 13 | Insider with DB superuser edits an audit row, then recomputes the chain | Lab 9 break-it | Anchor or keyed MAC catches it; write down what still would not be caught |
| 14 | Log injection and PII | Put `\n{"level":"ERROR"...}` and a fake token in a name field | One JSON log line; no secrets in logs |
| 15 | Mass assignment and IDOR in nested objects | `PATCH` with `role`, `plan`, `tenant_id`, `__proto__`, nested ids | Ignored or 400 |

**Key-compromise drill (timed).** Simulate a leaked JWT signing key: declare an incident, deploy a new signing key and remove the old from verification, force re-authentication, and from the audit log answer: which tokens were issued with the old key after the suspected leak time, which tenants did those tokens act in, and which tables did they touch. README 13.4 gives the reference timeline (T+15 min new key deployed, T+1 h re-auth complete). Record your own times.

## 9. Stretch goals

1. **ReBAC sharing**: implement folder and document sharing with relation tuples and a `Check` API, then reproduce the "new enemy problem" (remove a user from a folder, then add a document; stale replica read shows the document) and fix it with a consistency token.
2. **Cell-based routing and shuffle sharding**: run 4 app instances as cells, route tenants by a routing table, give each tenant 2 of 4 workers by shuffle sharding, and measure the blast radius of a poison tenant (`C(4,2) = 6` shards, so fully affected tenants are about 1/6).
3. **Per-tenant encryption keys with BYOK**: an enterprise tenant supplies its own KEK reference; revoking it makes data unreadable within the DEK cache TTL; test the time-to-effect.
4. **mTLS between control plane and data plane** with short-lived certificates and workload identity; show that an authenticated service cannot act as a confused deputy for another tenant (token exchange with a narrowed audience).
5. **WebAuthn/passkey enrollment** (server side) with recovery codes that are not weaker than the login.
6. **Anomaly alerts on audit data**: login from two continents within minutes, mass export, privilege grant outside a change window, canary credential use; each with a test event and a runbook entry (use the module 12 alerting stack).
7. **Policy as code**: move authorization decisions into a policy engine (OPA/Cedar-style, or your own tiny evaluator) with unit tests for every role-action pair.

## 10. Deliverables

```
m13-project/
  service/                 your control plane
  migrations/              schema with data classification and RLS
  threat-model.md          R27: DFD, STRIDE table, top-12 with TEST ids
  tests/                   isolation suite (A1-A2), acceptance.sh, unit tests, red-team scripts
  redteam-log.md           section 8 results
  runbooks/                key-compromise, tenant-isolation incident, restore-with-ledger, rotation, DSAR
  design.md                the design document
```

`design.md` follows `templates/design-doc.md`:

| Section | Content for this project |
|---|---|
| 1 Summary | What the control plane guarantees, the isolation model chosen (pool + RLS, with the escape hatch of dedicated databases) and why, the headline numbers (quiet-tenant p99 ratio, admitted-versus-offered for the noisy tenant, rotation failures = 0). |
| 2 Requirements | R1-R31 with pass/fail evidence; NFRs from section 5; non-goals (multi-region active-active, SAML) stated. |
| 3 Estimation | Tenants, users, requests; **audit volume**: 1,000,000 users x 20 actions per day = 20,000,000 events per day = 231 per second average, about 700 per second at 3x peak; at 300 B per event 6.0 GB per day and about 2.2 TB per year; login capacity (`cores / hash seconds`) and memory (`concurrent logins x hash memory`); KMS unwrap rate with and without the DEK cache (`active tenants / TTL`); rate-limiter memory per tenant; per-tenant metric series. |
| 4 API | The table of section 2 with auth, idempotency, error model, rate-limit headers, versioning. |
| 5 Data model | ERD (tenants, users, memberships, api_keys, tenant_keys, projects, documents, audit_event, tenant_quota, erasure_ledger) with PKs, FKs, uniqueness, RLS policy, data classification column, partitioning for audit and retention. |
| 6 Architecture | Trust-boundary diagram; where authN, authZ, rate limiting and RLS sit; KMS boundary; audit path; queue with fair dequeue; failure domains. |
| 7 Trade-offs | At least four decisions with numbers: pooled versus schema/database per tenant for each plan; session versus signed tokens; central versus local policy decision; per-tenant versus global audit chain (lab 9 serialization numbers); DEK cache TTL; hash cost versus login capacity. |
| 8 Failure analysis | KMS down, policy store down (fail closed), Redis limiter down (what happens: fail closed for expensive endpoints, bounded local fallback), poisoned tenant, key leak, restore of old backup, retry storm after 429, partial deletion. 8.3 is the threat model summary and red-team results. |
| 9 Capacity plan | Instances, DB sizing, connection pooler sizing (pool of N under transaction mode), KMS quotas, audit storage, with measured knees next to predictions. |
| 10 Rollout | Shadow-mode for new limiter rules, RLS rollout on existing tables (enable policy in `PERMISSIVE`-free steps, backfill `tenant_id`, `NOT VALID` constraints), key-rotation schedule, canary and rollback. |
| 11 Open questions | With owners and resolution experiments. |

## 11. Rubric

Score each criterion 0-3 (0 missing or wrong, 1 partial, 2 meets, 3 strong). 8 criteria, 24 possible; 18 or more passes; 22 or more is excellent.

| Criterion | 1 (partial) | 2 (meets) | 3 (strong) |
|---|---|---|---|
| Threat model (R27) | A diagram and a list; threats unranked; no tests linked | DFD with boundaries, assets, adversaries incl. malicious tenant, >= 30 threats, top-12 with decisions and test ids | Also: attack trees with cost/detectability, LINDDUN pass on privacy, "accept" decisions signed with owners, model updated from red-team findings |
| Isolation (R7-R13) | App-level filters only, or RLS without the matrix | Typed scoping + FORCE RLS + isolation matrix green; unset tenant gives zero rows; uniform 404 | Also: pooler-leak test in CI, role-attribute and RLS-coverage checks fail the build, background jobs and caches proven scoped |
| Authentication (R3-R6) | Passwords hashed but weak parameters or enumeration possible | Argon2id/scrypt with measured parameters, bounded pool, rotating refresh with reuse detection, hashed API keys | Also: capacity model validated by load test, step-up and recovery design, token algorithm/audience tests complete (A3) |
| Quotas and fairness (R14-R18) | Global limiter or non-atomic check | Per-tenant atomic buckets, concurrency caps, cost-aware export, fair queue; A5 numbers within tolerance | Also: limiter bypass catalogue tested, per-tenant dashboards find the noisy tenant in < 60 s, shadow-mode rollout plan |
| Audit (R19-R20) | Logs exist but mutable or incomplete (no denials) | Append-only chain in the same transaction, denied attempts logged, verify + anchor, tamper and truncation detected | Also: keyed MAC or per-tenant chain with measured throughput, tenant deletion vs audit retention reconciled, export for customers |
| Encryption and keys (R21-R23) | One key for everything or no context binding | Per-tenant KEK, per-object DEK, AEAD with context, algorithm/version stored, rotation under load with zero failures | Also: crypto-shredding proven on a restored backup, KMS-outage behavior tested, emergency rotation timed |
| Privacy and lifecycle (R24-R26) | Soft delete only | Full state machine, resumable fan-out, ledger replay on restore, DSAR script | Also: derived-copy scan regression test, retention enforced by partition drops, completion certificates |
| Evidence and design doc (R27-R31, sections 8-10) | Claims without commands; red-team log partial | All 11 sections; every number has a command and seed; red-team log complete with fixes | Also: sensitivity analysis, honest residual-risk register, a timed key-compromise drill with a scoped-breach answer |

Common deductions: any cross-tenant success in the isolation matrix (cap of 1 on Isolation); a secret found in the repo or logs (cap of 1 on Encryption and keys); audit written outside the transaction with no outbox proof (cap of 1 on Audit); "we would add tests later" for any top-12 threat (-1 on Threat model).
