# Module 13 review: Security, privacy and multi-tenancy

Twenty-two self-check questions with answers, then four interview prompts with a scoring rubric. Answer each question in writing before opening the answer; aim for the mechanism plus one number or one concrete failure. Section references are to `README.md`. This is engineering guidance, not legal advice.

---

## Part 1: Self-check questions

**Q1.** What are the three questions every request answers, in order, and what is "blast radius"?

<details><summary>Answer</summary>

Authentication (who is this), authorization (is this principal allowed this action on this resource), accountability (can we later prove who did what). A bug in any is a vulnerability. Blast radius is how much is exposed or lost if one credential, one tenant's code path or one node is compromised. Good designs choose mechanisms whose failure is bounded (short-lived credentials, per-tenant keys, cells) and make the secure path the default path (section 2).
</details>

**Q2.** Walk through Shostack's four questions and STRIDE. What do you apply STRIDE to?

<details><summary>Answer</summary>

What are we working on (a DFD with trust boundaries), what can go wrong (STRIDE per element and per boundary crossing), what are we going to do about it (mitigate, eliminate, transfer, accept with an owner), did we do a good enough job (each mitigation becomes a test, alert or runbook step). STRIDE: Spoofing, Tampering, Repudiation, Information disclosure, Denial of service, Elevation of privilege. Apply it to every data flow that crosses a trust boundary and to every store; a 12-element DFD with 10 crossings yields 40-80 candidate threats of which 10-15 matter, so triage is the skill. In a multi-tenant system the adversary that must never be out of scope is the malicious authenticated tenant.
</details>

**Q3.** Why is salted SHA-256 not a password hash? What do you use, and what is the capacity consequence?

<details><summary>Answer</summary>

It is designed to be fast: a GPU does 10^9-10^10 per second, so an 8-character lowercase-and-digit space (2.8 x 10^12) falls in about 5 minutes and a billion-word dictionary in 0.1 s. Use a slow, salted, memory-hard function (Argon2id at least m = 19 MiB, t = 2, p = 1; scrypt, bcrypt cost at least 10, or PBKDF2 with at least 600,000 iterations only when FIPS requires it), stored as a PHC string so you can upgrade on login. Consequence: login is a deliberate CPU and memory amplifier (at 100 ms per hash an 8-core box tops out near 80 logins/s and 64 concurrent hashes hold about 1.2 GiB), so rate-limit before hashing, bound the hashing pool, and still hash for unknown users to avoid an enumeration oracle (labs 2 and 3).
</details>

**Q4.** An attacker floods `/login` with random nonexistent usernames. Your service returns a uniform error and hashes a dummy value. What went wrong and what is the fix?

<details><summary>Answer</summary>

The uniform behavior removed the enumeration oracle but made every unknown-user attempt as expensive as a real one, so the attacker can saturate the hashing capacity without guessing anything (lab 3: legitimate reads dropped to about 16% success with a 150 ms hash). Fix: a limiter keyed on dimensions the attacker cannot rotate cheaply (per-IP with IPv6 by /64, a global login budget) applied **before** hashing, a bounded hashing pool that sheds when full, and a separate login service or pool so other endpoints survive. A per-account limiter alone does not help because each request names a different account.
</details>

**Q5.** Sessions versus signed tokens: trade-offs and the sound hybrid.

<details><summary>Answer</summary>

Opaque server-side sessions give immediate revocation and small cookies but need a shared store lookup (about 0.2-1 ms in-DC) and cross-service access is awkward. Self-contained tokens verify in microseconds with no state and work across services, but cannot be revoked before `exp` without a deny-list (which is state again), and a leaked signing key forges everything. Hybrid: the browser holds an opaque session cookie at a gateway/BFF, which mints 5-15 minute signed tokens for internal services, so revocation latency is bounded by the token lifetime and the long-lived secret never leaves the gateway. Use `HttpOnly; Secure; SameSite`, rotate the ID on login and privilege change, set idle and absolute timeouts.
</details>

**Q6.** List five JWT pitfalls that have produced real vulnerabilities and the structural fix for each.

<details><summary>Answer</summary>

`alg: none` (the verifier has a configured allow-list of algorithms and never reads it from the token); RS256-to-HS256 algorithm confusion (bind each key to exactly one algorithm); unvalidated claims (always check `iss`, `aud`, `exp`, `nbf` and token type; verify the signature first, then semantics); `kid`/`jku`/`x5u` injection (keys only from a pre-configured trusted JWKS, selected by `kid` from that set); long-lived tokens with no revocation (short access tokens plus rotating refresh tokens with reuse detection: a reused refresh token revokes the whole family); also `localStorage` storage (XSS exfiltration) and sensitive data in a payload that is signed, not encrypted. RFC 8725 is the checklist (section 4.3).
</details>

**Q7.** Draw the Authorization Code flow with PKCE and say what `state`, the code challenge, exact `redirect_uri` and `nonce` each defend against.

<details><summary>Answer</summary>

Client creates a random `code_verifier` and sends `code_challenge = BASE64URL(SHA256(verifier))` with the authorize request; the user authenticates at the IdP (MFA happens there); the IdP redirects back with `code` and `state`; the client checks `state`, then POSTs the code with the verifier to the token endpoint; the IdP checks `SHA256(verifier)` against the stored challenge and returns tokens. `state` binds the callback to the browser session that started the flow (login CSRF); PKCE means a stolen authorization code cannot be redeemed without the verifier; exact-match `redirect_uri` stops open-redirect and prefix-match tricks that send the code to an attacker; `nonce` binds the ID token to the session (replay). The implicit and password grants are deprecated; OAuth is delegation, OIDC is the identity layer, and a bare access token is not proof of login.
</details>

**Q8.** How should API keys be stored and verified, and why is a fast hash acceptable for them but not for passwords?

<details><summary>Answer</summary>

Format `prefix_<key_id>_<secret>` with at least 128 (prefer 256) random bits, a recognizable prefix for secret scanners, shown once, bound to a tenant with scopes, optional expiry and IP allow-list, `last_used_at`, two active keys per credential for zero-downtime rotation. Store only a hash, look up by `key_id`, compare in constant time. A fast hash (SHA-256) is sufficient because the secret has 256 bits of entropy: brute force is infeasible regardless of hash speed, and a slow hash would only burn CPU on every request. Passwords have low entropy, which is why they need slow hashing.
</details>

**Q9.** RBAC, ABAC and ReBAC: when do you pick each, and what is the Zanzibar "new enemy problem"?

<details><summary>Answer</summary>

RBAC for coarse capabilities (cheap, auditable; role explosion and no "own documents only"), ABAC for contextual rules (expressive, hard to audit "who can read X"), ReBAC for sharing and hierarchies (relationship tuples `object#relation@subject`, answers "who can see this"; needs a dedicated store and consistency model). Real systems combine them. New enemy problem: Alice removes Bob from a folder, then adds a sensitive document to it; if the check for Bob reads a stale replica from before the removal he sees the document. Zanzibar's zookie, an opaque consistency token returned on content writes and presented on later checks, forces the authorization read to be at least as fresh as the content version: causal consistency applied to security. A central authorization service gives one audited place for policy at the price of a hop and a new critical dependency that must fail closed.
</details>

**Q10.** How does Postgres RLS enforce tenant isolation, and what conditions make it fail silently?

<details><summary>Answer</summary>

A policy predicate (`tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid`) is appended to every query; `WITH CHECK` constrains writes; `FORCE ROW LEVEL SECURITY` applies it to the table owner too. It silently stops working when: the application connects as a superuser or a role with `BYPASSRLS`; a table is created without RLS enabled; the tenant is set with a session-level `SET` under a transaction-pooling proxy (the next client on that server connection inherits it: lab 5 shows an unauthenticated client reading 100,000 rows of another tenant); the policy uses non-leakproof functions or subqueries that change the plan; or the tenant setting reverts to `''` instead of NULL after first use (the cast then errors on reused connections; `NULLIF` fixes it). RLS is a backstop under typed application scoping, not a replacement, and CI should assert no app role is superuser or `BYPASSRLS` and every tenant table has RLS.
</details>

**Q11.** How do you make IDOR structurally hard, and why return 404 rather than 403?

<details><summary>Answer</summary>

Make the unscoped query unrepresentable (a repository API that requires a tenant scope type only authentication can produce), put RLS underneath, use non-guessable ids as defense in depth (not authorization), return the same status, body and approximate timing for "does not exist" and "exists but not yours" so the endpoint is not an enumeration oracle (lab 2: 200-versus-404 across ids 1-200 reveals exactly which ids exist in the other tenant), and run an automated cross-tenant matrix in CI for every endpoint and verb.
</details>

**Q12.** Explain SSRF with the Capital One chain, and the design-level mitigations.

<details><summary>Answer</summary>

A server-side component that fetches attacker-supplied URLs was made to call the instance metadata service (IMDSv1), which returned temporary IAM credentials; they were over-privileged, so S3 data was read. Three chained design failures: an SSRF-capable component, a credential endpoint reachable without a session token, and non-least-privilege. Mitigations: egress allow-list or proxy; resolve the host once and connect to the pinned IP (defeats DNS rebinding); block loopback, private, link-local and multicast ranges including IPv6 and IPv4-mapped forms and the decimal/short spellings that defeat string filters; no blind redirects (re-validate each hop); run fetchers in a segment with no route to internal services; IMDSv2-style session tokens with hop limits; least-privilege roles so a stolen credential is bounded (lab 10).
</details>

**Q13.** How do you secure a webhook receiver and why does a valid signature not suffice?

<details><summary>Answer</summary>

Verify an HMAC over `timestamp.body` with a constant-time comparison (or hash both sides first), reject timestamps older than a tolerance (5 minutes is a common default), and deduplicate by event id in a durable store shared by all instances kept at least as long as the tolerance window; apply the event idempotently. A valid signature proves who sent a message, not that this is its first delivery: without a timestamp and dedupe, a captured valid payload credits an account again every time it is replayed (lab 10: three replays gave 300 credits for one 100-credit event). Rotate the secret with an overlap window and sign with the newest while verifying with both.
</details>

**Q14.** List five rate-limit bypasses and the fix for each. What are the three controls often conflated?

<details><summary>Answer</summary>

Keying on a client-supplied `X-Forwarded-For` (trust only the entry your own edge appended, count from the right); keying on IPv4 while the attacker has an IPv6 /64 (key on the /64 or /56); un-normalized usernames (`Alice@x.com`, `alice+1@x.com`; normalize first); limits per URL string while the action is reachable via `/v1`, `/v2`, trailing slashes or GraphQL batching (limit per resource and action); non-atomic check-then-increment (use an atomic increment or Lua script); a botnet staying under the per-IP limit (add per-account, per-target and global limits, priorities, caching). The three controls: **rate limit** (protect from overload, 429 + `Retry-After`), **quota** (business entitlement, distinct error), **concurrency limit** (protect shared resources: DB pool, workers).
</details>

**Q15.** A noisy tenant degrades others. Give the mechanisms in the order you need them, and how it presents.

<details><summary>Answer</summary>

Per-tenant rate limits and quotas at the edge (token bucket: admitted is about `burst + rate x time`); per-tenant concurrency limits (bulkheads; lab 4: without them a compliant 20 req/s of slow requests still starves others); fair queuing for async work (per-tenant queues, round robin or deficit round robin, so a million queued jobs do not make everyone wait 500 s at 2,000 jobs/s); cost-aware charging (rows scanned, CPU-ms); statement timeouts and query governors; isolation by placement (move the heavy tenant to its own cell or shard, which is why the tenant-to-resource mapping is data). Presentation: all tenants' p99 rise at the same time as one tenant's request count or CPU share spikes, one shard's pool wait dominates, queue lag grows for tenants other than the heavy one; the diagnostic is per-tenant metrics with a cardinality budget (top-N tenants individually, the rest bucketed). Tenant-aware components: cache keys, queues, limiters, search filters, logs, background jobs, object paths.
</details>

**Q16.** Compare pool, schema-per-tenant, database-per-tenant and silo/cell isolation. What is shuffle sharding?

<details><summary>Answer</summary>

Pool: lowest marginal cost, logical isolation only, highest noisy-neighbor risk, one migration (many small tenants). Schema per tenant: medium isolation, catalog bloat (10,000 tenants x 50 tables is 500,000 tables and about 1.5 million relations with indexes), N migrations. Database per tenant: strong isolation, easy per-tenant backup and restore, fleet management cost. Silo/cell: strongest isolation and data residency, highest operational cost, needs automation. Real products tier them, so the mapping tenant to cell/shard/key/region must be data. Cells contain a failure to `1/N` of tenants. Shuffle sharding gives each tenant a random subset of `k` of `N` workers: with N = 8, k = 2 there are 28 shards, a poison tenant fully harms about 3.6% of tenants and leaves the rest at least one healthy worker (README 10.1; drill 6).
</details>

**Q17.** Describe envelope encryption, why encryption context matters, and what crypto-shredding is.

<details><summary>Answer</summary>

A KEK lives in the KMS/HSM and only wraps small keys; a DEK per object (or tenant/file) encrypts data locally with an AEAD (AES-256-GCM or ChaCha20-Poly1305) and is stored only in wrapped form beside the data. Benefits: bulk crypto stays local and fast, every unwrap is an authorized logged KMS call (audit and kill switch), rotation re-wraps small keys instead of re-encrypting terabytes. The encryption context (AAD) binds a wrapped key and ciphertext to its tenant and purpose, so copying a row to another tenant does not decrypt (confused-deputy defense; lab 6) provided the context comes from the authenticated principal, never from the request. Crypto-shredding: destroy the tenant's (or subject's) key and every copy of the data, including backups, becomes unreadable in one O(1) operation. Operational points: cache unwrapped DEKs with a bounded TTL (5,000 req/s would otherwise exceed KMS quotas; with 2,000 active tenants and a 60 s TTL the load is about 33 unwraps/s), design for KMS being down, never reuse a nonce under one GCM key (random 96-bit nonces are safe only to about 2^32 messages per key), store algorithm id and key version with each ciphertext for agility.
</details>

**Q18.** How do you rotate a secret with no downtime? What is the minimum overlap, and what must exist besides the happy path?

<details><summary>Answer</summary>

Add `v2` as valid for verification and use it for new signing, let consumers fetch it, wait the overlap, retire `v1` from verification, then delete the material. The overlap is at least `max(token lifetime, cache TTL) + clock skew` (15 min tokens, 5 min cache, 2 min skew: 17 minutes). Retiring early breaks in-flight tokens; late extends exposure. Rotation that has never been exercised does not work: rehearse quarterly and keep a tested **emergency path** (rotate now, accept all sessions dying) because the day of a leak is not the day to invent it. Prefer workload identity and short-lived credentials to remove long-lived secrets ("secret zero") where possible; scan for leaks in CI; never log secrets; separate secrets per environment.
</details>

**Q19.** What must an audit log contain, how is it made tamper-evident, and what can a hash chain not detect?

<details><summary>Answer</summary>

Who (principal, including impersonator and on-behalf-of), what (action, resource, before/after hash or diff for sensitive changes), when (trusted time), where (IP, device, request id), outcome including **denied** attempts; no secrets or full PII (store references and hashes); append-only; written in the same transaction as the action or via an outbox. Tamper evidence: `h_i = H(h_{i-1} || canonical(record_i))`, so altering or deleting row j invalidates everything after it (lab 9: editing row 500 is reported at 500). A chain does **not** detect truncation of the tail, nor an insider who can rewrite the whole chain and knows the algorithm; anchor the latest hash and count externally (a different trust domain, object-lock storage, a transparency log) and consider a keyed MAC with a key the database cannot read. The cost is serialization: a global chain behind a lock handles about 6,000 inserts/s regardless of client count in lab 9, so shard by tenant at scale. Audit retention conflicts with tenant deletion, hence references and hashes.
</details>

**Q20.** How do you honor erasure when data sits in immutable logs and backups? What deadlines and penalties apply under GDPR?

<details><summary>Answer</summary>

Combine: keep PII out of immutable stores (events carry an opaque subject token; PII lives in a mutable store), crypto-shred the residue with per-subject (or per-tenant) keys, record an **erasure ledger** of salted hashes of erased subject ids that every restore procedure replays before the restored data serves traffic (lab 7: a restored old backup brought the subject back until the ledger was replayed), bound backup retention (for example 35 days) and state it in the policy, and scan every store for residual copies (search indexes, caches, warehouses, third-party processors). Log compaction with tombstones is eventual and leaves downstream copies; rewriting logs is expensive and breaks offsets and signatures. GDPR: data-subject requests are due within one month (extendable), breach notification to the regulator within 72 hours of awareness where feasible (the processor must tell the controller without undue delay), penalties up to EUR 20 million or 4% of worldwide annual turnover, whichever is higher; pseudonymized data is still personal data, anonymized data is out of scope but hard to achieve.
</details>

**Q21.** Give the layers of DDoS and where each is mitigated. Why can you not just scale the origin?

<details><summary>Answer</summary>

L3/4 volumetric (UDP floods, reflection and amplification via DNS, NTP, memcached; a 1.35 Tbps memcached reflection hit GitHub in 2018): absorb at an anycast CDN or scrubbing service with more capacity than any single attacker, BCP 38 at ISPs, keep the origin address undisclosed and firewalled to the CDN. L4 (SYN/ACK floods): SYN cookies, connection-rate limits, stateless filtering at the edge. L7 (HTTP floods, slow-loris, HTTP/2 Rapid Reset (CVE-2023-44487), expensive-endpoint abuse): WAF rules, per-client and per-cost limits, timeouts, caching (a 1-second micro-cache reduces 10,000 req/s of bots to about one origin fetch per distinct URL per second, if the cache key ignores random query strings), challenges, load shedding by priority. You cannot out-scale the origin because the attacker rents bandwidth and requests cheaper than you provision CPU (16 cores at 5 ms per request is 3,200 req/s; 10,000 bots at 1 req/s each is 3x that). Shed early and cheaply, prioritize health checks and paid traffic, bound everything, and avoid mitigations that amplify load (client retries without jittered backoff).
</details>

**Q22.** What belongs in a supply-chain and secure-defaults baseline, and how do you operate a key-compromise incident?

<details><summary>Answer</summary>

Pinned dependencies with lockfiles and hash verification, an internal mirror, review of new and updated packages (typosquatting, dependency confusion), an SBOM so "are we affected by CVE-X" takes minutes, signed artifacts and provenance (Sigstore, SLSA), ephemeral CI credentials via OIDC, minimal non-root containers with read-only filesystems, a measurable patch SLA (for example critical internet-exposed within 72 hours). Secure defaults: new tables with RLS on, endpoints denied until a policy is attached, private buckets, TLS only, secure cookies, least-privilege service accounts from templates, timeouts and size limits everywhere, errors with correlation ids not stack traces. Key-compromise drill (JWT signing key): T+0 declare; T+15 min new key deployed and the old removed from verification (accepting all sessions die); T+1 h forced re-authentication complete and an audit query for forged-token use; T+24 h root cause. Scope using tenant-scoped audit logs and per-tenant keys so the answer is "these tenants and tables", not "we cannot rule anything out".
</details>

---

## Part 2: Interview prompts

Time-box each to 30-40 minutes aloud with a whiteboard. Use the same rubric for all four.

### Prompt 1: "Design authentication and authorization for a B2B SaaS."

You are building a B2B SaaS with 10,000 customer organizations. Some want SSO with their own IdP. API access is by key. Design authN and authZ end to end, including what happens when the IdP is down and when an employee leaves a customer.

Strong answer signals: resolves tenant before authentication (subdomain or discovery) and again from the token; passwords with Argon2id, rate limiting before hashing, bounded hashing pool, uniform errors, breached-password check; OIDC Authorization Code with PKCE, `state`, `nonce`, exact redirect URIs, per-tenant IdP configuration, SCIM for provisioning **and deprovisioning**; MFA with WebAuthn preferred and a recovery flow that is not weaker than login; session cookie at a gateway with short-lived internal tokens, rotating refresh with reuse detection; API keys hashed with prefix and scopes and two active for rotation; RBAC for coarse capability, ownership/ReBAC for object scope, ABAC conditions; central versus local policy decision, deny by default, fail closed with a bounded decision cache; RLS and typed scoping underneath; audit of every denial; mTLS and token exchange between services (confused deputy); what happens with the IdP down (local break-glass admin, cached sessions with bounded TTL, never fail open).

Red flags: "use JWT" with no lifetime or revocation story; tenant taken from a request body; authorization only at the gateway; lockout as the only brute-force defense; no offboarding path.

### Prompt 2: "How do you isolate tenants in a shared database? A customer says they saw another customer's data. Go."

Strong answer signals: the isolation spectrum (pool, schema, database, silo/cell) chosen by tenant size and contract with the mapping as data; defense in depth (typed scoping, RLS with `FORCE`, non-superuser role, `SET LOCAL`, per-tenant keys, per-tenant limits, cache and queue namespacing, background-job context); the isolation test matrix in CI, the pooler leak, the role-attribute check; for the incident: declare, preserve evidence, contain with the fastest safe lever (flag, revoke, read-only), scope with tenant-scoped audit data (which tenants, objects, window), then root-cause (unscoped query, session state through a pooler, shared cache key, job with service identity); notification clocks (72 hours from awareness), customer communication, blameless review, a regression test; knows what *not* to do (delete logs, restart blindly, announce a cause early).

Red flags: "add a WHERE clause everywhere"; "UUIDs make it safe"; no mention of caches, pools or background jobs; no scoping story.

### Prompt 3: "Design GDPR erasure for a system with Kafka, a data warehouse and nightly backups."

Strong answer signals: starts with a data map and the classification of fields; keeps PII out of immutable stores (subject tokens); per-subject (or per-tenant) envelope keys and crypto-shredding for the residue, with sizing (5 million subjects x about 100 B of wrapped key is about 500 MB, a few KMS keys not millions); an erasure ledger of salted hashes replayed on every restore, a verification check that fails a restore that would serve erased subjects; bounded backup retention stated in policy; compaction/tombstones for keyed topics and their limits; derived copies (search, caches, warehouse, third-party processors, support tools) each with an acknowledged deletion step and a "scan every table" regression test; DSAR within one month with automation; idempotent, resumable deletion; the audit-versus-deletion tension (references and hashes in audit records); pseudonymized versus anonymized.

Red flags: "delete the row"; "backups age out" with no restore procedure; unsalted hash of an email in the ledger; ignoring the warehouse.

### Prompt 4: "A free-tier customer's script just took down your API for everyone. Design the protections, then handle a 10,000-IP botnet on the login endpoint."

Strong answer signals: per-tenant token buckets sized to plans with admitted-equals-burst-plus-rate-times-time arithmetic, atomic distributed counters, `429` with `Retry-After`; concurrency limits and cost-aware charging; fair queuing for async work (a 1,000,000-job backlog is 500 s in a FIFO at 2,000 jobs/s); statement timeouts; per-tenant metrics with a cardinality budget; placement as the ultimate fix; limit **before** expensive work; for the botnet: per-IP limits fail (each source is polite), so layer per-account limits with progressive delay (not hard lockout, which is a victim DoS), breached-password rejection, MFA, risk scoring with graduated responses and shadow mode, CDN/WAF challenge adaptively, global login budget and bounded hashing pool so other endpoints survive, shed by priority, caching for anonymous pages; knows the bypass catalogue (XFF, IPv6 /64, normalization, non-atomic counters); communicates and measures (before/after numbers).

Red flags: a single global rate limit; "scale up the origin"; unlimited retries; CAPTCHA as the first and only line.

### Scoring rubric (all prompts)

Score each dimension 0-4 (0 absent, 1 mentioned, 2 correct but generic, 3 correct with numbers and trade-offs, 4 teaches the interviewer something). Total out of 32.

| Dimension | What a 3-4 looks like |
|---|---|
| Threat framing | Draws boundaries, names assets and adversaries (including the malicious authenticated tenant), ranks threats, ties mitigations to tests |
| Mechanism accuracy | Correct about hashing, token validation, PKCE, RLS and pooling, envelope encryption, rate-limit algorithms, GDPR clocks; no rolled-own crypto |
| Isolation and blast radius | Structural controls (typed scope, RLS, per-tenant keys, cells, shuffle sharding) layered, with the failure each one still leaves |
| Quantification | Capacity of hashing, KMS call rates, token-bucket admission, audit volume, shard counts, with units and assumptions |
| Abuse and availability | Limiters before expensive work, concurrency and cost limits, fair queues, load shedding, DDoS layers, retry-storm awareness |
| Privacy and lifecycle | Data map, minimization, crypto-shredding, ledger replay on restore, retention, DSAR automation |
| Detection and response | Audit design (denials, tamper evidence, anchor), alerts on impossible events, incident roles, containment before diagnosis, scoping from audit data, notification clocks |
| Communication | Structured, states assumptions, prioritizes, admits uncertainty, avoids security theater |

Interpretation: 26-32 staff-level; 20-25 senior; 14-19 mid-level with gaps (usually missing quantification, structural isolation or the operational half of security); under 14 revisit sections 4, 5, 8 and 10 and redo labs 2, 4 and 5.
