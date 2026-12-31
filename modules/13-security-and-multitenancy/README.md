# Module 13: Security, Privacy and Multi-Tenancy

Security is not a feature you add; it is a property of the boundaries you draw. Every earlier module in this
curriculum asked "does it work, and does it scale". This one asks "who is allowed to make it work, what
happens when someone who is not allowed tries anyway, and what is the blast radius when we are wrong". A
design with no answer to the third question has an unbounded blast radius by default.

Companion files (written alongside this lesson): `labs.md` (8 labs), `project.md` (a multi-tenant control
plane for a SaaS), `drills.md` (estimation and reasoning drills), `review.md` (self-check and interview
prompts). Exercises are language-agnostic: they are specified by HTTP, SQL, CLI and metrics. Code examples in
this lesson are Rust (edition 2024, std only unless marked illustrative) and all compile.

## 1. Why it matters, and what goes wrong without it

Most large breaches are not exotic cryptographic attacks. They are design-level failures that an hour of
threat modeling would have exposed:

* **Capital One, 2019.** A server-side request forgery (SSRF) in a WAF-adjacent workload let an attacker make
  the server call the EC2 instance metadata service (IMDSv1), which returned temporary IAM credentials; those
  credentials were over-privileged and could read S3 buckets with customer data. Three design failures
  chained: an SSRF-capable component, a credential endpoint reachable without a session token, and
  non-least-privilege. AWS later introduced IMDSv2, which requires a session token obtained by a `PUT`
  request, specifically to break simple SSRF.
* **Equifax, 2017.** An unpatched Apache Struts vulnerability on an internet-facing system. The root cause
  was operational (patch latency and incomplete asset inventory), not clever exploitation.
* **Log4Shell, December 2021 (CVE-2021-44228).** A logging library performed JNDI lookups on log message
  content. Untrusted input flowed into a powerful interpreter nobody realized was in the data path. It is the
  canonical example of why "what does this dependency do with my data" is a design question.
* **SolarWinds, 2020, and the xz backdoor, 2024 (CVE-2024-3094).** Supply-chain compromise: the malicious
  code arrived through the build or maintainership path, not through your code.
* **IDOR in every era.** `GET /invoices/1234` returns the invoice without checking that it belongs to the
  caller. Not a "vulnerability in a library"; a missing line of authorization that no scanner reliably finds
  because it requires knowing the business rule.

In multi-tenant systems the stakes concentrate. A single missing `WHERE tenant_id = ?` in a pooled
database turns one bug into a cross-customer data breach: every customer's trust, your contracts, and often
your regulatory standing are exposed at once. A noisy tenant that is not rate-limited turns one customer's
traffic spike into everyone's outage.

Staff-level security skill is not memorizing the OWASP Top 10. It is:

1. Drawing the trust boundaries and knowing which components are in which zone.
2. Choosing mechanisms whose failure is **bounded** (short-lived credentials, per-tenant keys, cells).
3. Making the secure path the default path, so that the lazy implementation is also the safe one.
4. Having a rehearsed answer to "a key leaked at 03:00; what do you do in the first hour".

## 2. Mental model: boundaries, principals, and the three questions

Every request answers three questions, in this order, and a bug in any one is a vulnerability:

1. **Authentication (AuthN):** who is this? (identity proof)
2. **Authorization (AuthZ):** is this principal allowed to do this action on this resource? (policy)
3. **Accountability:** can we later prove who did what? (audit)

Add the cross-cutting questions: is the data protected where it sits (at rest), where it moves (in transit),
and while it is processed (in use, usually plaintext in memory)? And what is the **blast radius** if one
credential, one tenant's code path, or one node is compromised?

The map you keep in your head is a data-flow diagram with **trust boundaries**: lines across which data moves
between components with different privilege or different owners. Attacks concentrate at boundaries.

```mermaid
flowchart LR
  subgraph Internet["Untrusted: internet"]
    U[Browser / mobile client]
    A[Attacker]
  end
  subgraph Edge["DMZ: edge"]
    CDN[CDN + WAF]
    LB[Load balancer / TLS termination]
  end
  subgraph App["Semi-trusted: application zone"]
    API[API service]
    AUTHZ[AuthZ / policy service]
    W[Async workers]
  end
  subgraph Data["Trusted: data zone"]
    DB[(Postgres, RLS)]
    KMS[[KMS]]
    Q[(Queue)]
  end
  subgraph Third["Other owners"]
    IDP[Identity provider]
    PAY[Payment provider webhook]
  end
  U -->|TLS| CDN --> LB --> API
  A -.->|same path| CDN
  API --> AUTHZ
  API --> DB
  API --> Q --> W --> DB
  API -->|envelope keys| KMS
  U -->|OIDC redirect| IDP
  PAY -->|signed webhook| LB
```

Principles that fall out of the picture:

* **Defense in depth.** Each boundary re-validates; never rely on "the caller upstream already checked".
* **Least privilege.** Every principal (human, service, job) gets the minimum permissions for the minimum
  time. The measure is blast radius, not intention.
* **Fail closed.** If the policy service is down, deny (or serve a cached decision with an explicit,
  bounded TTL). A fail-open authorization path is an outage that is also a breach.
* **Complete mediation.** Every access to every resource goes through the check. Caching a decision is a
  deliberate, time-bounded relaxation.
* **Secure by default.** New endpoints, tables and queues start closed. Opting in to exposure is the act that
  needs review.
* **Do not roll your own cryptography.** Use vetted libraries and protocols; design the *system* around
  them. The Rust examples in this module that implement SHA-256 or a XOR "cipher" are teaching devices and say so.

## 3. Threat modeling

Threat modeling is structured pessimism applied before the code exists, when changes are cheap. Shostack's
four questions are the whole method: **What are we working on? What can go wrong? What are we going to do
about it? Did we do a good enough job?**

### 3.1 Process

1. **Draw the data-flow diagram (DFD):** external entities, processes, data stores, data flows, and trust
   boundaries (as in Section 2). If you cannot draw it, you do not know the system yet.
2. **Enumerate threats per element and per boundary crossing.** STRIDE is the checklist.
3. **Rate and decide:** mitigate, eliminate (remove the feature), transfer (use a managed service), or accept
   (written, with an owner). Rate by likelihood x impact, or simply High/Medium/Low with justification. The
   older DREAD scoring is largely abandoned because its scores were not reproducible between reviewers.
4. **Validate:** each mitigation becomes a test, an alert, or a runbook step. A mitigation with no test is
   a hope.

### 3.2 STRIDE

| Letter | Threat | Violates | Typical mitigation | Example in a SaaS API |
|---|---|---|---|---|
| S | Spoofing | Authentication | Strong auth, MFA, mTLS, signed webhooks | Forged webhook from "the payment provider" |
| T | Tampering | Integrity | MACs/signatures, TLS, immutable logs, DB constraints | Client edits `price_cents` in the request body |
| R | Repudiation | Non-repudiation | Audit log, signed receipts, time sync | Admin denies deleting a tenant |
| I | Information disclosure | Confidentiality | AuthZ, encryption, minimal responses, error hygiene | IDOR; stack trace with SQL in a 500 body |
| D | Denial of service | Availability | Rate limits, quotas, timeouts, bulkheads, CDN | One tenant's export job starves the worker pool |
| E | Elevation of privilege | Authorization | Least privilege, input validation, sandboxing | Mass assignment sets `role=admin` |

Apply STRIDE to **each data flow that crosses a trust boundary** and to each store. A DFD with 12 elements
and 10 boundary crossings typically yields 40-80 candidate threats, of which perhaps 10-15 matter. The skill
is triage, not volume.

### 3.3 Abuse cases and attack trees

Use-case thinking asks "what does the legitimate user want". **Abuse-case** thinking asks "what does a
motivated adversary want, and what is the cheapest way". Write them as user stories with a hostile actor:

* "As a competitor, I want to enumerate all customer IDs so that I can estimate your customer count."
* "As a fraudster, I want to test 10,000 stolen cards using your `POST /payment-methods` so that I learn
  which are live." (card testing: the API is the oracle)
* "As a departing employee, I want to export all tenant data before my access is revoked."

An **attack tree** puts the goal at the root ("read another tenant's data") and decomposes into OR/AND
branches (steal a token, find an IDOR, exploit an SQL injection, get a support engineer to impersonate). Annotate
leaves with cost and detectability. You then defend the cheapest branches first and make the remaining ones
*loud* (alerts) rather than impossible.

Also consider the privacy-specific framework **LINDDUN** (linking, identifying, non-repudiation, detecting,
data disclosure, unawareness, non-compliance), which does for privacy what STRIDE does for security.

### 3.4 Assets and adversaries

Rank assets: credentials and keys (highest, because they unlock everything), regulated personal data,
financial data, intellectual property, availability, reputation. Rank adversaries by capability: opportunistic
scanner, credential stuffer, malicious tenant (an authenticated attacker, the most underestimated in
multi-tenant systems), compromised dependency, insider, nation-state. Your design must say which of these it
defends against. "Nation-state" is usually answered with "out of scope, we limit blast radius and detect";
"malicious authenticated tenant" can never be out of scope for a multi-tenant product.

## 4. Authentication

### 4.1 Passwords and hashing

Never store passwords; store the output of a **slow, salted, memory-hard** password hash so that a database
leak does not become a credential leak. General-purpose hashes (SHA-256, SHA-512) are designed to be fast, which
is exactly wrong: a modern GPU computes billions of SHA-256 hashes per second (order of 10^9 to 10^10 per GPU,
approximate), so an unsalted SHA-256 database falls to a dictionary in minutes.

| Function | Resistant to | Current guidance (verify against the latest OWASP Password Storage Cheat Sheet) | Notes |
|---|---|---|---|
| **Argon2id** | GPU, ASIC, side-channel (hybrid) | Minimum: m = 19 MiB, t = 2, p = 1; or m = 46 MiB, t = 1, p = 1. RFC 9106 gives heavier recommendations (e.g. m = 64 MiB, t = 3, p = 4 as the memory-constrained option). | Winner of the 2015 Password Hashing Competition. Default choice for new systems. |
| **scrypt** | GPU (memory-hard) | N = 2^17 (128 MiB with r = 8), r = 8, p = 1 | Fine, but Argon2id has better tuning knobs. |
| **bcrypt** | GPU (weakly), not ASIC-grade | Work factor at least 10 | **Silently truncates input at 72 bytes**; pre-hash or cap length. Memory use is ~4 KiB, so FPGA-friendly. |
| **PBKDF2-HMAC-SHA256** | CPU-hard only | At least 600,000 iterations (OWASP 2023) | Use only when FIPS compliance requires it. |

Mechanics you must know:

* **Salt:** a unique random value (at least 16 bytes) per password, stored next to the hash. It defeats
  precomputed rainbow tables and forces per-user attack cost. A salt is not secret.
* **Pepper:** a secret key (HMAC applied to the password before hashing, or applied to the hash), stored
  *outside* the database (KMS or HSM). It means a DB-only leak is not enough. Cost: rotation requires a
  versioned scheme (`pepper_id` stored per row) and re-hash on next login.
* **Encoding:** store the PHC string (`$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>`). Parameters travel with
  the hash, which makes **upgrade-on-login** possible: on a successful login, if stored params are weaker than
  current policy, re-hash and update.
* **Verification must be constant-time** with respect to the hash comparison (Section 12.1).
* **Capacity, the part people forget.** Login is a deliberate CPU and memory amplifier. At 19 MiB per hash
  and 64 concurrent logins you hold about 1.2 GiB. If one hash costs 100 ms on one core, an 8-core box
  sustains at most about 80 logins/s (approximate), and an attacker who sends 200 login attempts/s with random
  usernames has just denied service to your real users **without guessing any password**. The mitigation is
  rate limiting *before* hashing, a bounded hashing worker pool with a queue limit, and (for unknown
  usernames) still doing a dummy hash so that response time does not reveal which usernames exist.
  Lab 3 has you measure this on your machine.

Policy: NIST SP 800-63B favors length over composition rules, discourages forced periodic rotation, and
recommends checking candidates against breached-password lists. The Have I Been Pwned range API supports
this with k-anonymity: you send the first five hex characters of the SHA-1 of the password and receive all
matching suffixes, so the service never sees the full hash.

**Credential stuffing** (replaying username/password pairs from other breaches) is the dominant attack on
login endpoints, and it succeeds at low single-digit percent rates because people reuse passwords. It is
distributed, so per-IP limits alone fail. Layer: per-account failure counters with progressive delay (not
hard lockout, which is a DoS vector against the victim), per-IP and per-ASN velocity, device fingerprints,
breached-password rejection, MFA, and anomaly detection on the ratio of failures to successes globally.

### 4.2 Sessions versus tokens

| Dimension | Server-side session (opaque ID in cookie) | Self-contained token (JWT-like) |
|---|---|---|
| State | Server stores session (Redis/DB) | Stateless: claims are in the token |
| Revocation | Immediate: delete the row | Hard: valid until `exp` unless you keep a deny-list (which reintroduces state) |
| Per-request cost | One store lookup (about 0.2-1 ms to Redis in-DC) | CPU for signature verify (microseconds for HMAC, ~50-100 microseconds for RSA-2048 verify, approximate) |
| Cross-service | Needs shared session store or gateway | Any service with the verification key can check it |
| Size | 16-32 bytes | 300 bytes to several KB; sent on every request |
| Failure mode | Session store down means everyone logged out or denied | Signing key leak means total forgery; stale claims (role changed) honored until expiry |
| Best for | Browser apps, first-party, need instant logout | Service-to-service, short-lived delegation, third-party APIs |

A common and sound hybrid: browser holds an opaque session cookie to a gateway/BFF; the gateway mints
**short-lived (5-15 minute)** signed tokens to internal services. Revocation latency is then bounded by the
token lifetime, and the long-lived secret never leaves the gateway.

**Cookie hygiene:** `HttpOnly` (no JS access, limits XSS theft), `Secure` (TLS only), `SameSite=Lax` or
`Strict` (CSRF defence in depth), narrow `Path` and `Domain`, a `__Host-` prefix to prevent subdomain overwrite.
Session IDs: at least 128 bits from a CSPRNG (OWASP requires at least 64 bits of entropy; 128 is the
sensible floor). **Rotate the ID on login and on privilege change** (prevents session fixation). Set both an
idle timeout and an absolute timeout.

### 4.3 JWT pitfalls

A JWT is `base64url(header).base64url(payload).signature`. It is signed, not encrypted: anyone can read the
payload. Known failure modes, each of which has produced real CVEs in real libraries:

1. **`alg: none`.** A library that honors the header's algorithm accepts an unsigned token. Fix: the verifier
   has an *allow-list* of algorithms fixed by configuration; never read it from the token. (Disclosed
   widely in 2015.)
2. **Algorithm confusion (RS256 to HS256).** The attacker takes the server's *public* RSA key, switches the
   header to HS256, and signs with the public key as the HMAC secret. A verifier that picks the algorithm
   from the header and the key from a single "key" variable accepts it. Fix: bind each key to exactly one
   algorithm.
3. **Unvalidated claims.** Signature valid but `aud` is another service, `iss` is another issuer, `exp` has
   passed, or the token is a refresh token being used as an access token. Always validate `iss`, `aud`, `exp`,
   `nbf`, and token type.
4. **`kid`/`jku`/`x5u` injection.** If the header can name where to fetch the key, the attacker names their
   server. Fix: keys come only from a pre-configured trusted JWKS URL, selected by `kid` from that set.
5. **Sensitive data in the payload.** It is readable by the client and any proxy log.
6. **Long lifetimes with no revocation path.** Use short access tokens plus rotating refresh tokens with
   **reuse detection**: if an already-used refresh token is presented, revoke the whole token family, since one
   copy was stolen.
7. **Storing tokens in `localStorage`.** Any XSS exfiltrates it. Prefer `HttpOnly` cookies for browsers.

RFC 8725 ("JSON Web Token Best Current Practices") is the authoritative checklist. The Rust example in
Section 12.2 shows the order of operations that applies to any signed token: **verify the MAC first, then
trust the fields, then check semantics (expiry, audience)**.

### 4.4 OAuth 2.0, OpenID Connect and SSO

OAuth 2.0 (RFC 6749) is **delegated authorization**: let an app act on your behalf at a resource server
without giving it your password. OpenID Connect (OIDC) is an **identity layer** on top that adds an ID token
(a JWT asserting who authenticated, when, and how) and a standard `userinfo` endpoint. "Sign in with X" is
OIDC. Do not use a bare OAuth access token as proof of login (the classic "OAuth is not authentication"
mistake).

The flow you must be able to draw is **Authorization Code with PKCE** (RFC 7636), now the recommended flow for
all clients, including confidential ones (RFC 9700, OAuth 2.0 Security Best Current Practice):

```mermaid
sequenceDiagram
  participant B as Browser (user)
  participant C as Client app
  participant A as Authorization server (IdP)
  participant R as Resource server (API)
  C->>C: code_verifier = random(43-128 chars); challenge = BASE64URL(SHA256(verifier))
  C->>B: redirect to /authorize?response_type=code&client_id&redirect_uri&scope&state&code_challenge&code_challenge_method=S256
  B->>A: GET /authorize (user logs in, consents; MFA happens here)
  A->>B: 302 redirect_uri?code=XYZ&state=...
  B->>C: GET redirect_uri?code=XYZ&state=...
  C->>C: verify state equals the one we stored (CSRF defence)
  C->>A: POST /token (code, redirect_uri, code_verifier)
  A->>A: SHA256(verifier) must equal stored challenge
  A->>C: access_token (+ id_token, refresh_token)
  C->>R: GET /api  Authorization: Bearer access_token
```

What each parameter defends against:

* `state`: binds the callback to the browser session that started the flow (login CSRF).
* `code_challenge` / `code_verifier` (PKCE): an attacker who steals the authorization code (via a malicious
  app on the same device, or a leaked URL) cannot redeem it without the verifier.
* Exact-match `redirect_uri` registration: open redirect or prefix matching lets an attacker steer the code to
  their server. Never accept wildcard redirects.
* `nonce` (OIDC): binds the ID token to the session, defeating ID-token replay.
* The **implicit flow** (token in the URL fragment) and the **resource-owner password** grant are deprecated
  by the security BCP.

Other flows: **client credentials** (service-to-service, no user), **device authorization** (RFC 8628, TVs
and CLIs), **token exchange** (RFC 8693, swap an inbound user token for a narrower downstream token, the
correct answer to confused-deputy problems between services). Sender-constrained tokens (mTLS-bound, RFC 8705,
or DPoP, RFC 9449) make a stolen bearer token useless without the client's key.

**SSO for B2B SaaS** adds enterprise federation: SAML 2.0 (older, XML signatures, notorious for
signature-wrapping bugs) or OIDC per tenant, plus **SCIM** (RFC 7644) for automated user provisioning and,
critically, **deprovisioning**. The design implication: identity configuration is *per tenant* (which IdP, which
domains, whether SSO is enforced), and "tenant" must be resolvable *before* authentication (by subdomain,
email domain discovery, or an explicit tenant slug).

### 4.5 MFA

| Factor | Phishing-resistant | Notes |
|---|---|---|
| SMS OTP | No | SIM-swap, SS7, real-time phishing proxies. Better than nothing; weakest option. |
| TOTP (RFC 6238; HOTP is RFC 4226) | No | 6 digits, 30 s step, HMAC-SHA1 by default. Shared secret is at rest on the server: encrypt it (Section 8). Rate-limit verification: 10^6 codes, so 5 attempts per window. |
| Push approval | Partly | Vulnerable to "MFA fatigue" spamming; mitigate with number matching. |
| **WebAuthn / passkeys** | **Yes** | Public-key credential scoped to the origin, so a phishing site on another origin gets nothing. Server stores only a public key. Best option. |

Design for the unhappy path: recovery codes (single-use, hashed like passwords), a recovery flow that is not
weaker than the login (account recovery is the favourite attack route), step-up authentication for
sensitive actions (change email, add API key, export data).

### 4.6 API keys

An API key is a long-lived bearer credential for a machine. Done well:

* Format `sk_live_<key_id>_<secret>` where `key_id` is a short public identifier (indexed lookup), and
  `<secret>` is at least 128 bits (prefer 256) from a CSPRNG. The recognizable prefix lets secret scanners
  (GitHub secret scanning, your own pre-commit hooks) find leaks and lets you auto-revoke.
* **Store only a hash.** Because the secret is high-entropy, a fast hash (SHA-256) is sufficient; slow hashes
  buy nothing against 256 random bits and would cost you CPU on every request. Look up by `key_id`, then
  constant-time compare the hash.
* Show the key **once**. Associate it with a tenant, scopes, an optional expiry, an optional IP allow-list,
  and `last_used_at` for hygiene.
* Support **two active keys per credential** so that rotation has zero downtime (see Section 7).

### 4.7 mTLS and service-to-service identity

In mutual TLS both sides present certificates, so a service proves *which workload* it is, not merely that it
holds a shared secret. Operationally this means: an internal CA (or a managed one), **short-lived
certificates** (hours to days, auto-renewed) so that revocation is mostly unnecessary, and a workload identity
naming scheme such as SPIFFE IDs (`spiffe://prod/ns/billing/sa/invoicer` in the certificate's URI SAN, issued
by SPIRE or a service mesh). Public-web certificate lifetimes are also shrinking: the CA/Browser Forum has
approved a schedule that reduces the maximum to 47 days by 2029, which makes automation (ACME) mandatory,
not optional.

mTLS authenticates the **caller workload**. It does **not** say whether the *end user* behind the call may do
the thing. Propagate user context (a signed, audience-restricted token) and authorize on both the workload
and the user. A service that uses its own powerful identity for whatever a user asks is the **confused
deputy**: the classic example is a file-conversion service with write access to all storage that a user
tricks into writing to another tenant's path. Fix: act *with the caller's authority* (pass-through or token
exchange), or validate that the user is entitled to the resource named in the request before using the
service's own power.

## 5. Authorization

Authentication tells you the principal; authorization is where multi-tenant systems actually break. The
bugs are logic bugs, so they need *structural* defences, not just careful review.

### 5.1 Models

| Model | Decision is based on | Strengths | Weaknesses | Choose when |
|---|---|---|---|---|
| ACL | A list on each resource | Simple, direct | Does not scale to "who can see X" audits; no inheritance | Few resources, few principals |
| **RBAC** | Roles assigned to users; permissions on roles | Auditable, familiar, cheap to evaluate (set lookup) | Role explosion (hundreds of roles); cannot express "own documents only" without extra data | Most B2B apps for coarse permissions (admin, member, billing) |
| **ABAC** | Attributes of subject, resource, action, environment | Expressive (department = resource.department AND time in business hours) | Hard to audit ("who can read X?" requires evaluating the whole space); policy sprawl | Regulated or contextual rules |
| **ReBAC** | Graph relationships between principals and objects | Natural for sharing, folders, orgs, nested groups; answers "who can see this" | Needs a dedicated store and consistency model; more moving parts | Document-sharing, collaboration, hierarchical orgs |

Most real systems combine them: RBAC for coarse capability ("can manage billing"), ReBAC or ownership checks
for object scope ("this project"), ABAC predicates for conditions (tenant status, IP range, MFA recency).

### 5.2 Zanzibar-style ReBAC

Google's Zanzibar ("Zanzibar: Google's Consistent, Global Authorization System", USENIX ATC 2019) stores
authorization as **relation tuples** `object#relation@subject` (the subject may itself be a set, such as
`group:eng#member`) and evaluates `Check(object, relation, subject)` by walking a configurable userset
rewrite (for example, `viewer` includes `editor`; a document's `viewer` includes its parent folder's
`viewer`).

```
doc:roadmap#parent@folder:q3
folder:q3#viewer@group:eng#member
group:eng#member@user:alice
=> Check(doc:roadmap#viewer@user:alice) = true   (alice -> eng -> folder q3 -> doc roadmap)
```

The paper reports operating at order of 10^7 checks per second across Google with p95 latency in the low
milliseconds (approximate; consult the paper for exact figures). The part to internalize is the consistency
problem it solves, the **new enemy problem**: Alice removes Bob from a folder, *then* adds a sensitive
document to it. If the check for Bob reads a stale replica from before the removal, Bob sees the document. Zanzibar
returns a **zookie** (an opaque consistency token) on content writes; later checks present it so the
authorization read is at least as fresh as the content version. This is a causal-consistency requirement
(Module 05) applied to security. Open-source systems in this family are SpiceDB and OpenFGA.

**Trade-off:** a centralized authorization service gives one audited place for policy and answers "who can
access X" for access reviews, at the cost of a network hop on every request (cache decisions with short TTLs
and accept the bounded staleness explicitly) and a new critical dependency that must fail closed.

### 5.3 Policy engines

Policy-as-code (Open Policy Agent with Rego; AWS's Cedar language; Casbin) separates decision from
enforcement: the application is the **policy enforcement point (PEP)**, the engine is the **policy decision
point (PDP)**. Deploy the PDP as a sidecar or in-process library (microseconds to a millisecond) rather than
a remote call when latency matters. Benefits: policies are versioned, reviewed, and unit-tested like code.
Risks: policy bugs are now deployed artifacts with their own rollout path, and an engine that is not
consulted on a new endpoint protects nothing, which is why the secure-default is **deny unless a route is
explicitly annotated** and why you test for "every route has a policy".

### 5.4 Row-level security (RLS)

Application-layer filtering depends on every developer remembering a `WHERE` clause, forever. **Postgres
row-level security** moves the filter into the database, as a policy that is appended to every query:

```sql
CREATE TABLE invoices (
  id         bigserial PRIMARY KEY,
  tenant_id  uuid        NOT NULL,
  amount_cents bigint    NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ON invoices (tenant_id, created_at);

ALTER TABLE invoices ENABLE ROW LEVEL SECURITY;
ALTER TABLE invoices FORCE ROW LEVEL SECURITY;   -- applies to the table owner too

CREATE POLICY tenant_isolation ON invoices
  USING      (tenant_id = current_setting('app.tenant_id', true)::uuid)  -- filters reads/updates/deletes
  WITH CHECK (tenant_id = current_setting('app.tenant_id', true)::uuid); -- constrains inserted/updated rows

-- Per request, inside the transaction:
BEGIN;
SET LOCAL app.tenant_id = '6f1c7f0e-5a1b-4a0e-9c55-0d2f4d5a7e11';
SELECT * FROM invoices WHERE id = 42;     -- returns nothing if it belongs to another tenant
COMMIT;
```

Details that decide whether this works:

* The application must connect as a role that is **not** a superuser and does **not** have `BYPASSRLS`;
  superusers and `BYPASSRLS` roles skip policies. Table owners skip them unless `FORCE ROW LEVEL SECURITY`.
* `current_setting('app.tenant_id', true)` returns NULL when unset, so `tenant_id = NULL` is not true and the
  row set is empty: **it fails closed**. Dropping the `true` argument would raise an error instead, also safe.
* Use `SET LOCAL` (transaction-scoped), never a session-level `SET`, under **PgBouncer in transaction
  pooling mode**: a session-level setting leaks to the next client that reuses that server connection, which is
  a cross-tenant leak that no test with one connection will find.
* Index on `(tenant_id, ...)`; the policy predicate is part of every plan. Measure the overhead: for
  simple equality policies it is typically small (a few percent), but policies with subqueries or non-leakproof
  functions can defeat index use (approximate; measure with `EXPLAIN` in Lab 5).
* RLS is a **backstop**, not the only control. Keep the application-level scope too; RLS guarantees that the
  bug in the application is not a breach.

### 5.5 Anti-IDOR by construction

Insecure direct object references are authorization bugs on identifiers. Defences in order of strength:

1. **Make the unscoped query unrepresentable.** Section 12.4 shows a repository whose `get` requires a tenant
   type that only authentication can produce. There is no code path to forget the filter.
2. **RLS** underneath.
3. **Non-guessable IDs** (UUIDv4/v7, ULIDs): reduces enumeration and scraping but is **not** authorization;
   treat it as defence in depth only.
4. **Uniform not-found:** return the same status, body and (approximately) timing for "does not exist" and
   "exists but not yours" (404 for both). Otherwise the endpoint is an enumeration oracle.
5. Test: for every endpoint, an automated test authenticates as tenant B and requests tenant A's object IDs and
   asserts failure. This is the isolation test suite in the project.

## 6. Common vulnerabilities, in system-design terms

Think of each as a missing invariant at a boundary.

| Vulnerability | Missing invariant | Design-level mitigation | Detect with |
|---|---|---|---|
| **Injection** (SQL, command, template, log) | Data never becomes code | Parameterized queries only; no string-built SQL; ORM escape hatches reviewed; least-privilege DB role (no DDL) | Static analysis; fuzzing; DB audit of unusual statements |
| **SSRF** | Server only calls allowed destinations | Egress allow-list / proxy; resolve DNS once and pin the IP (defeats DNS rebinding); block link-local `169.254.0.0/16` and private ranges; IMDSv2; do not follow redirects blindly | Egress logs; metadata-service access alerts |
| **IDOR / BOLA** | Every object access is scoped to the principal | Section 5.5 | Cross-tenant tests; anomaly on 404/403 ratios per principal |
| **CSRF** | State-changing requests come from our origin's intent | `SameSite` cookies; anti-CSRF token; verify `Origin`/`Referer`; require custom header for JSON APIs | Reject rate of missing/invalid tokens |
| **Replay** | A message is accepted once, recently | Nonce + timestamp + signature; idempotency keys; short expiry. Stripe-style webhooks sign `timestamp.payload` and reject timestamps older than a tolerance (5 minutes by default) | Duplicate-nonce counter |
| **Enumeration** | Responses and timing do not reveal existence | Uniform errors on login, signup, password reset ("if that account exists, we emailed it"); dummy hashing; rate limits per source and per target | Many distinct identifiers from one source |
| **Mass assignment** | Clients set only fields they may set | Explicit input DTO allow-list (never bind the request body onto the model); separate admin-only fields. (Famous 2012 GitHub/Rails incident.) | Schema tests; property-fuzz on extra fields |
| **Rate-limit bypass** | The limiter keys on something the attacker cannot rotate | See below | Limiter-bypass tests |
| **XXE / deserialization / zip-slip** | Parsers do not follow attacker-controlled references | Disable external entities; no native object deserialization of untrusted data; canonicalize paths | Dependency and SAST scans |
| **Race conditions (TOCTOU)** | Check and act are atomic | Single-use tokens consumed with `UPDATE ... WHERE used = false RETURNING`; DB constraints; idempotency | Concurrent-request tests |

**Rate-limit bypass catalogue** (each is a real pattern; each has a fix):

* Key on `X-Forwarded-For` taken from the client: the attacker sets it to a random value per request. Fix:
  trust only the entry appended by *your own* edge, count hops from the right.
* Key on IPv4 address while the attacker has an IPv6 `/64` (2^64 addresses): key on `/64` (or `/56`) prefixes.
* Key on username as typed: `Alice@x.com` vs `alice@x.com` vs `alice+1@x.com`. Normalize before keying.
* Limit per endpoint but the same action is reachable at `/v1/` and `/v2/`, with GraphQL batching, or a
  trailing slash. Limit per **resource and action**, not per URL string.
* Non-atomic check-then-increment: 100 concurrent requests all read "count = 9 of 10". Use an atomic
  increment (Redis `INCR`/Lua, or a conditional update).
* Distributed botnet: each IP stays under the per-IP limit. Add per-account, per-target and global limits.

## 7. Secrets management and rotation

A **secret** is any value whose disclosure grants access: passwords, API keys, signing keys, database
credentials, TLS private keys, webhook secrets.

**Rules.** Never in source control (including history; rotate if it ever was). Never baked into images. Avoid
long-lived secrets entirely where **workload identity** exists: instead of a stored cloud access key, a
workload presents a platform-issued token (Kubernetes service account token, an OIDC identity from the CI
system) and exchanges it for short-lived credentials. This removes "secret zero" (the secret you need to
fetch other secrets) from your deployment pipeline. Where you must keep secrets, use a secrets manager (HashiCorp
Vault, AWS Secrets Manager, GCP Secret Manager) that provides access control, audit, versioning and rotation.

**Dynamic secrets** (Vault's database secrets engine is the canonical example) invert the model: the app
requests credentials; the manager creates a database user valid for a **lease** (say 1 hour) and revokes it
afterward. A leaked credential is then useful for minutes, and each credential is attributable to a requester.

**Rotation without downtime** requires **overlap**. The universal pattern:

```mermaid
sequenceDiagram
  participant S as Secret store
  participant P as Producer (issues/validates)
  participant C as Consumers
  Note over P: T0: key v1 active
  S->>P: T1: add v2 (both valid for verify; v2 used for new signing)
  P->>C: T2: consumers fetch v2 (poll/refresh)
  Note over P,C: T3: wait max token lifetime + cache TTL + clock skew
  S->>P: T4: retire v1 (verify rejects v1)
  Note over P: T5: delete v1 material
```

The overlap window must be at least `max(token lifetime, cache TTL) + clock skew`. Retiring early breaks
in-flight tokens; retiring late extends exposure. Rotation that has never been exercised **does not work**:
exercise it quarterly, and *always* have the emergency path (rotate now, accept the outage of in-flight
tokens) documented, because the day you need it is not the day to invent it.

**Anti-leak controls:** pre-commit and CI secret scanning; environment variables are convenient but visible in
`/proc/<pid>/environ`, crash dumps and child processes, so file-mounted secrets with tight permissions or direct
fetch are preferable; never log secrets (redact by type: a `Secret<T>` wrapper whose `Debug` prints
`[redacted]`); separate secrets per environment so staging compromise does not reach production.

## 8. Encryption

### 8.1 In transit

TLS 1.3 (RFC 8446) for everything, including internal east-west traffic (the flat internal network is a
trust assumption that most breach post-mortems disprove). Disable TLS 1.0/1.1, prefer 1.3, use HSTS on public
sites, automate certificate issuance and renewal. Cost: a TLS 1.3 handshake is one round trip (0-RTT resumption
exists but is replayable, so allow it only for idempotent requests). Terminating TLS at the load balancer
puts plaintext on the internal hop; re-encrypt to backends or use mTLS in the mesh when the internal zone is not
fully trusted.

### 8.2 At rest

| Layer | Protects against | Does not protect against | Cost |
|---|---|---|---|
| Disk/volume encryption (LUKS, EBS, cloud disk) | Stolen disk, decommissioned hardware, snapshot leak | Anyone with a live DB connection, SQL injection, a compromised app | Near zero (hardware AES-NI; a few percent at most) |
| Database TDE / file-level | Same plus raw datafile access | Same | Low |
| **Application-level / field-level** | A DB admin, a backup thief, a SQL injection that dumps tables | A compromised application (it holds or can request the key) | Loss of server-side queryability: no `LIKE`, no range index on ciphertext |
| Client-side (end-to-end) | Even the operator | Endpoint compromise | You cannot search, de-duplicate, or recover forgotten keys |

Field-level encryption makes sense for the few columns whose exposure is disastrous (national IDs, tokens
granted by third parties, health data). Queryability tricks: a **blind index** (an HMAC of the plaintext,
under a separate key, stored in a column) allows exact-match lookup without revealing plaintext; it leaks
equality (which rows share a value), so use it only where that leak is tolerable. Range and substring search
over ciphertext is a research area, not a production default.

### 8.3 Envelope encryption and KMS

Encrypting everything directly with a master key in a KMS does not scale (every operation is a network call,
KMS payloads are small, and KMS has request-rate quotas) and exposes the master key to hot-path code. The
standard design is **envelope encryption**:

* **KEK** (key-encryption key / master key): lives in the KMS or an HSM and never leaves it. Used only to wrap
  and unwrap small keys.
* **DEK** (data-encryption key): generated per object (or per tenant, per file, per table partition),
  used locally with an AEAD cipher (AES-256-GCM or ChaCha20-Poly1305), then stored **only in wrapped form**
  next to the data.

```mermaid
sequenceDiagram
  participant App
  participant KMS
  participant DB as Datastore
  Note over App,DB: Write path
  App->>KMS: GenerateDataKey(kek=tenant/acme, context={tenant:acme})
  KMS-->>App: DEK (plaintext) + wrapped DEK
  App->>App: AEAD-encrypt(DEK, nonce, plaintext, aad=context)
  App->>DB: store ciphertext, nonce, wrapped DEK, kek_version
  App->>App: zeroize plaintext DEK
  Note over App,DB: Read path
  App->>DB: fetch ciphertext + wrapped DEK
  App->>KMS: Decrypt(wrapped DEK, context={tenant:acme})
  KMS-->>App: DEK (only if caller authorized AND context matches)
  App->>App: AEAD-decrypt
```

Why this design is worth the trouble:

* **Bulk crypto stays local and fast** (gigabytes per second with AES-NI) while key custody stays in the KMS.
* **Every unwrap is an authorized, logged KMS call.** That is an audit trail and a kill switch: revoke the
  caller's grant and data becomes unreadable without touching the data.
* **Encryption context** (AAD) binds ciphertext to its tenant and purpose: a wrapped key copied from tenant A's
  row to tenant B's will not unwrap under B's context. This is a direct defence against confused-deputy and
  cut-and-paste attacks.
* **Re-wrapping is cheap.** Rotating a KEK means re-wrapping DEKs (small), not re-encrypting terabytes. KMS
  providers rotate the KEK's backing material automatically (AWS KMS customer-managed keys: annually by
  default; old versions are retained to decrypt old wrapped keys).
* **Crypto-shredding.** Destroy the tenant's KEK and every backup copy of their data is cryptographically
  unreadable (Section 10.3). AWS KMS enforces a 7-30 day waiting period on key deletion, deliberately.
* **Per-tenant keys** give a per-tenant blast radius and are the usual "bring your own key" enterprise
  feature; the cost is KMS key count, KMS request volume, and cold-start latency for unwrapping.

**Operational numbers.** Cache unwrapped DEKs in memory for a short TTL (seconds to minutes) so that 5,000
requests/s do not become 5,000 KMS calls/s: KMS endpoints have per-account request quotas of the order of
thousands per second for symmetric operations (approximate; check your provider's current limits) and add a
network round trip of roughly 5-20 ms. A cached DEK trades a bounded window of key exposure in process memory
for availability and latency. Decide the TTL deliberately, and design for the KMS being unavailable (cached
keys keep serving reads; writes that need new DEKs fail or use pre-fetched DEKs).

**AEAD discipline.** AES-GCM with a 96-bit random nonce is safe only up to about 2^32 messages per key
(NIST SP 800-38D); **reusing a nonce under the same key is catastrophic** (it leaks the XOR of plaintexts and
lets an attacker forge). Per-object DEKs make this a non-issue (one message per key); where one key encrypts
many messages use a counter or a misuse-resistant mode (AES-GCM-SIV) or XChaCha20-Poly1305 (192-bit nonce).

**Crypto agility.** Store the algorithm identifier and key version with every ciphertext
(`v1:aes256gcm:kek-7:...`), so you can introduce a new algorithm or migrate off a broken one by writing new
data under the new scheme and lazily or batch re-encrypting old data. Retrofitting this after the fact means a
flag day. The Rust example in Section 12.5 models the envelope flow as types with a toy cipher; in real systems
use a vetted AEAD from a maintained library, and prefer a higher-level library (Tink, libsodium's secretbox,
the AWS Encryption SDK) that makes nonce and format mistakes hard.

## 9. Abuse, fraud and denial of service

### 9.1 Rate limiting and quotas

Distinguish three controls that are often conflated:

| Control | Purpose | Granularity | Response |
|---|---|---|---|
| **Rate limit** | Protect the system from overload and brute force | Per second/minute, per principal, per endpoint | 429 + `Retry-After` |
| **Quota** | Enforce business entitlement | Per day/month, per tenant/plan | 402/403/429 with a clear body |
| **Concurrency limit** | Protect shared resources (DB pool, worker threads) | In-flight requests per tenant | 429/503, or queue with a bound |

Algorithms (Module 07 covers them in depth): **token bucket** (rate `r`, burst `b`: allows bursts up to `b`,
sustained `r`; the default choice), leaky bucket (smooths output), fixed window (cheap, but allows 2x burst at
window boundaries), sliding window log (exact, O(requests) memory) and sliding window counter (approximate,
O(1)). For a distributed limiter, keep the state in Redis with an atomic Lua script (a read-modify-write that
is not atomic is a bypass) or accept a local-limit-times-N approximation: N gateways each enforcing `limit/N`
tolerates imbalance poorly. The Rust example in Section 12.3 is a per-tenant token bucket in integer arithmetic.

Security-specific refinements: apply the limiter **before** expensive work (before password hashing, before
DB access); key limits on several dimensions at once (IP, account, tenant, API key, target resource); make the
cost of an operation part of the limiter (an export costs 100 tokens, a read costs 1); and return `Retry-After`
so that honest clients back off.

### 9.2 Fraud, velocity and bots

* **Velocity checks:** count events per entity over sliding windows (cards per device per hour, accounts per
  IP per day, password resets per email per day). Implement as counters or approximate sketches (Count-Min,
  HyperLogLog for distinct counts) in a fast store with TTLs. A rule such as "more than 5 distinct cards from
  one device in 10 minutes" blocks card testing cheaply.
* **CAPTCHAs and proof of work** raise attacker cost but also user friction (a measurable conversion hit) and
  are increasingly solved by paid human farms or models. Use them **adaptively**, only when risk score is
  elevated, not as the first line.
* **Bot traffic** is a large fraction of public web traffic (industry reports put automated traffic at
  roughly half; treat as approximate). Signals: missing or inconsistent headers, TLS fingerprint
  mismatches with the claimed User-Agent, request timing regularity, no JS execution, datacenter ASNs,
  impossible travel. Treat each as a feature feeding a score, with graduated responses (allow, challenge,
  throttle, block) rather than a binary block, and **shadow-mode** new rules first to measure false
  positives.
* **Design the API so abuse is uneconomical:** require email or phone verification before costly actions,
  cap free-tier resources hard, delay payouts, make trials need a payment method.

### 9.3 DDoS

Denial-of-service attacks target a resource; classify by the layer and the resource exhausted:

| Layer | Attack | Resource exhausted | Mitigation |
|---|---|---|---|
| L3/4 volumetric | UDP floods, **reflection/amplification** (DNS, NTP, memcached) | Bandwidth into your site | Absorption: anycast CDN/scrubbing with more capacity than the attack; upstream filtering (BGP flowspec/blackhole as the last resort); BCP 38 at ISPs |
| L4 protocol | SYN flood, ACK flood | Connection table, CPU | SYN cookies, connection-rate limits at the edge, stateless filtering |
| L7 application | HTTP floods, slow-loris, **HTTP/2 Rapid Reset**, expensive-endpoint abuse (search, login, export) | CPU, DB, worker pool, threads | WAF rules, per-client rate limits, request timeouts, caching, challenge pages, cost-aware limits |

Reference points (approximate; all publicly reported): in February 2018 a memcached-reflection attack
against GitHub peaked near 1.35 Tbps, using reflection with amplification factors in the tens of
thousands; in October 2023 the HTTP/2 "Rapid Reset" technique (CVE-2023-44487) drove record request-per-second
attacks in the hundreds of millions of requests per second against large providers. Lesson: you cannot buy
more bandwidth than the attacker can rent, so **absorb at an edge with more capacity than any single attacker**
(a CDN) and keep the origin's IP undisclosed and firewalled to accept only the CDN.

**Capacity arithmetic for L7.** If a login or search request costs 5 ms CPU, one core serves 200 req/s; a
16-core origin serves about 3,200 req/s. A botnet of 10,000 nodes each sending 1 req/s is 10,000 req/s, three
times your capacity, yet each source looks polite. Per-IP limits do nothing here; you need to shed load by
priority (authenticated users first, then known-good ASNs), cache aggressively (even a 1 second cache of an
anonymous page can cut origin load by orders of magnitude), and push challenges to the edge.

**Design principles under attack:**
* **Shed load early and cheaply.** The earlier a request is dropped, the less it costs (a SYN cookie is
  cheaper than a TCP connection is cheaper than a TLS handshake is cheaper than a parsed request is cheaper than
  a DB query).
* **Prioritize.** A health check and authenticated paid traffic should survive while anonymous traffic is
  degraded.
* **Bound everything:** header size, body size, connection count, request timeout, queue length (Module 02:
  an unbounded queue under overload is infinite latency).
* **Do not let mitigations amplify:** automatic retries by well-meaning clients multiply load during a
  partial outage (retry storms; Module 07), so combine rate limiting with jittered backoff.

In the lab you will flood an `sdm backend` behind HAProxy with `sdm load`, observe saturation, then apply
connection and rate limits at the load balancer. In HAProxy, a stick-table tracking request rate per source:

```
frontend fe_public
    bind :8080
    stick-table type ip size 1m expire 30s store http_req_rate(10s),conn_cur
    http-request track-sc0 src
    http-request deny deny_status 429 if { sc_http_req_rate(0) gt 200 }
    http-request deny deny_status 429 if { sc_conn_cur(0) gt 50 }
    default_backend be_app
```

Caveat for the lab: when everything comes from `127.0.0.1` there is one source, so a per-source limit will
also throttle your legitimate test traffic; key on a header or run the legitimate and attack load from
different containers.

## 10. Multi-tenancy

A **tenant** is a customer organization whose data, configuration, users and resource consumption must be
isolated from every other's. Multi-tenancy is the economic engine of SaaS (shared infrastructure, one
deployment) and its largest security and reliability risk.

### 10.1 Isolation models

```mermaid
flowchart TB
  subgraph Silo["Silo: stack per tenant"]
    S1[Tenant A: app + DB] 
    S2[Tenant B: app + DB]
  end
  subgraph Bridge["Bridge: shared app, DB or schema per tenant"]
    BA[Shared app tier]
    BA --> D1[(DB/schema A)]
    BA --> D2[(DB/schema B)]
  end
  subgraph Pool["Pool: everything shared, tenant_id column"]
    PA[Shared app tier] --> PD[(One DB, rows tagged by tenant_id, RLS)]
  end
```

| Model | Isolation strength | Cost per tenant | Noisy-neighbor risk | Ops complexity | Schema migration | Tenant offboarding | Choose when |
|---|---|---|---|---|---|---|---|
| **Pool** (shared tables, `tenant_id`, RLS) | Logical only; one bug can leak | Lowest (marginal cost of a row) | Highest; need quotas, fair queuing | Lowest per tenant, but needs strong guardrails | One migration for all | `DELETE ... WHERE tenant_id`, then vacuum; backups hold data | Many small tenants (thousands to millions), SMB/self-serve |
| **Schema per tenant** | Medium (separate namespaces, shared instance) | Low-medium | Medium (shared CPU/IO/buffer cache) | Catalog bloat: 10,000 tenants x 50 tables is 500,000 relations (plus indexes); tools like `pg_dump` and autovacuum slow down (approximate; test your scale) | N migrations, partial failure states | `DROP SCHEMA` | Hundreds of mid-size tenants, per-tenant customization |
| **Database per tenant** | Strong | Medium-high | Lower if instances differ; shared if one server | Connection and fleet management | N migrations, orchestrated | Drop DB; per-tenant backup/restore is trivial | Tens to low hundreds of larger tenants; compliance asks |
| **Silo** (separate stack/account/cell) | Strongest | Highest | Minimal | Highest, needs automation | Staged rollout per tenant | Tear down stack | Regulated, enterprise, data residency, very large tenants |

Real systems use **tiers**: pooled by default, a dedicated silo for enterprise customers who pay for it. This
forces the design rule that **the tenant-to-resource mapping must be data** (a routing table: tenant to cell,
shard, key, region), not code, so that moving a tenant is an operation, not a rewrite.

**Cell-based architecture** takes this furthest: partition the whole system into independent **cells**, each
serving a subset of tenants, with a thin routing layer above. A failure, bad deploy or poison tenant is contained
to one cell: if you have 20 cells, a total cell failure is a 5% outage. **Shuffle sharding** (described in the
AWS Builder's Library) refines it: assign each tenant a random subset of `k` of `N` workers; two tenants share
all `k` workers only with probability `1/C(N,k)`. With N = 8 and k = 2 there are `C(8,2) = 28` distinct
shards, so a poison tenant that kills its two workers harms, fully, about 1/28 of other tenants, and the rest
still have at least one healthy worker (their clients retry onto it).

### 10.2 Noisy neighbors and fairness

A noisy neighbor is a tenant whose consumption degrades others. The shared resources are: CPU, memory, DB
connections and IO, cache memory, queue throughput, network, and **hidden serialized resources** (a global
lock, a single-threaded component, a shared connection pool).

Mechanisms, in the order you usually need them:

1. **Per-tenant rate limits and quotas** at the edge (token bucket per tenant; Section 12.3). Burst allowance
   covers legitimate spikes; sustained rate is the plan's entitlement.
2. **Per-tenant concurrency limits** (bulkheads): at most `c` in-flight requests per tenant, so one tenant's slow
   queries cannot take the whole pool. Little's law gives the sizing: with a pool of `P` connections and a
   per-tenant cap `c`, you need `c < P` and `sum of caps` can exceed `P` only if you accept contention.
3. **Fair queuing for async work:** one logical queue per tenant, served round-robin or by **deficit round
   robin**, instead of one FIFO. In a single FIFO, a tenant that enqueues 1,000,000 jobs makes everyone else's job
   wait behind it for `1,000,000 / throughput` seconds (at 2,000 jobs/s that is over 8 minutes). Under
   **max-min fairness**, each tenant gets an equal share of capacity unless it demands less, in which case the
   leftover is redistributed; weights implement plan tiers.
4. **Resource-aware cost:** charge the limiter by cost (rows scanned, CPU-ms), not by request count.
5. **Isolation by placement:** move a heavy tenant to its own cell or shard. This is the ultimate fix and
   the reason the routing table is data.
6. **Statement timeouts and query governors** per role (`statement_timeout`, `idle_in_transaction_session_timeout`
   in Postgres), so one tenant's runaway report cannot hold locks or connections indefinitely.

How it presents: p99 latency rises for *all* tenants at the same time as one tenant's request count or CPU
share spikes; one shard's connection-pool wait time dominates; queue lag grows for tenants other than the
heavy one. The diagnostic is **per-tenant metrics** (latency, error rate, in-flight, rows/bytes), so tag every
metric and trace with `tenant_id`, with a cardinality budget: top-N tenants individually and the rest bucketed,
since 100,000 tenant-labelled time series per metric will itself overload Prometheus.

**Tenant-aware components:**

| Component | The leak or unfairness | Fix |
|---|---|---|
| Cache | Key collision across tenants (`user:42` is two people); one tenant's churn evicts everyone's hot keys | Namespace every key (`t:{tenant}:...`); per-tenant memory budget or separate instances for big tenants; never derive keys from user-supplied strings without escaping the separator |
| Queue/stream | Head-of-line blocking; hot partition when partitioning by tenant | Per-tenant queues or weighted fair dequeue; Kafka partitions keyed by `tenant+entity` and produce/fetch quotas per client |
| Rate limiter | One global limit lets one tenant consume it all | Per-tenant buckets nested inside a global one |
| Search/analytics index | Missing tenant filter returns others' documents | Mandatory filter injected in the query layer, or index/alias per tenant for large ones |
| Logs/metrics/traces | PII from tenant A visible to tenant B's support view | Tenant-scoped access to observability data; redaction |
| Background jobs | Job payload runs with a service identity, not tenant scope | Carry tenant context in the job; re-establish scope (and RLS setting) when executing |
| Object storage | Shared bucket, path prefix as the only separation | Per-tenant prefixes with IAM conditions, signed URLs scoped to one object and short-lived, or per-tenant bucket and key |

### 10.3 Data residency, deletion and offboarding

**Data residency** (GDPR transfer rules, sector or national localization laws) constrains *where* data lives
and sometimes where it may be *processed*. Design: tenant has a `home_region` assigned at creation and
immutable (or moved by an explicit migration); the routing layer sends the tenant's traffic to the home region's
cell; control-plane data (billing, tenant registry) is global but contains minimal personal data; **derived
copies** (search index, analytics warehouse, logs, backups, caches, support tools, error trackers) must obey
the same residency, and they are where residency promises most commonly fail.

**Offboarding** is a state machine, designed up front:

`active -> suspended (non-payment; read-only; data kept) -> pending_deletion (grace period, e.g. 30 days,
reversible) -> deleting (irreversible fan-out) -> deleted (tombstone + audit record only)`

The deletion fan-out must reach: primary DB rows, search indexes, caches, object storage, queues/dead-letter
queues, analytics warehouse, logs (see 11.3), backups, and any **third-party processors** (email provider,
support desk), each tracked as an acknowledged step with a completion certificate. Make deletion **idempotent
and resumable**: it will fail halfway. Per-tenant KEKs make the backup problem tractable by crypto-shredding;
without them you wait for backups to age out and say so in the retention policy.

## 11. Privacy and compliance engineering

### 11.1 Concepts engineers must know

This is engineering guidance, not legal advice; your counsel decides what applies.

* **GDPR** (EU, in force 2018): personal data is any information relating to an identifiable person
  (including IP addresses, device IDs, and pseudonymous IDs if they can be re-linked). Principles (Art. 5):
  lawfulness, purpose limitation, data minimization, accuracy, storage limitation, integrity and
  confidentiality, accountability. **Privacy by design and by default** (Art. 25). Rights: access (15),
  rectification (16), **erasure (17)**, restriction (18), portability (20), objection (21). Controller versus
  **processor** (Art. 28): when you host customers' end-user data, you are typically the processor and they are
  the controller, which determines who owes what to the data subject. Breach notification to the regulator
  within **72 hours** of awareness where feasible (Art. 33). Penalties for the most serious infringements:
  up to EUR 20 million or 4% of worldwide annual turnover, whichever is higher.
* Data subject requests (DSARs) generally must be answered within **one month** (extendable in complex
  cases), so you need an *automated, tested* path to find all data for a person across all stores.
* **CCPA/CPRA** (California): rights to know, delete, correct, and to opt out of the sale or sharing of
  personal information; response windows are measured in tens of days (45 days for requests, with extension).
* **Sector rules** you will meet: HIPAA (US health), PCI DSS (card data; the engineering response is to
  *never touch* PANs by using the provider's hosted fields or tokenization, shrinking scope), SOC 2 and ISO
  27001 (control frameworks, evidence-driven).

### 11.2 PII classification and minimization

Classify every field at schema-design time and keep the classification **in the schema** (column comments, a
data catalog, or tags in the ORM model) so tooling can act on it:

| Class | Examples | Handling |
|---|---|---|
| Public | Product name | None |
| Internal | Feature flags, non-sensitive config | Access controlled |
| Personal (PII) | Name, email, IP, device id | Encrypt at rest, retention limit, access logged, erasable |
| Sensitive / special category | Health, biometrics, government ID, precise location | Field-level encryption, strict access, separate store, explicit consent or legal basis |
| Secret | Credentials, keys, tokens | Secrets manager, never in logs |

Minimization is the cheapest control: data you did not collect cannot leak, cannot be subpoenaed, needs no
erasure pipeline. Pseudonymize (replace direct identifiers with a stable token, keep the mapping in a separate,
more tightly controlled store) so analytics can run on tokens; remember that pseudonymized data is still
personal data under GDPR, whereas truly **anonymized** data (not re-identifiable by reasonable means) is out
of scope, which is very hard to achieve: high-dimensional behavioural data is routinely re-identified.

### 11.3 Erasure in immutable logs and backups

The conflict: the right to erasure versus append-only logs (Kafka topics, event stores, WORM audit logs) and
backups that are deliberately immutable. Options:

| Approach | Mechanism | Strengths | Weaknesses |
|---|---|---|---|
| **Don't put PII in immutable stores** | Event carries `subject_id` (an opaque token); PII lives in a mutable store keyed by that token. Erase = delete the PII row; the log keeps only meaningless tokens | Simple, robust, cheap | Needs discipline at event-design time; analytics join required |
| **Crypto-shredding** | Encrypt PII fields (or the whole event) with a per-subject (or per-tenant) DEK; erase = destroy the key | Works on logs, backups, replicas, and data you cannot find; one O(1) operation | Key-per-subject management at scale (millions of keys: store wrapped DEKs in a normal table, one KEK above); you must be certain no plaintext copies exist; derived data not encrypted this way remains |
| **Log compaction / tombstones** | Kafka compacted topic: write a null value for the key; compaction eventually removes prior values | Native | Eventual (compaction lag), only for key-compacted topics, consumers' downstream copies remain |
| **Rewrite the log** | Batch job rewrites segments omitting the subject | Truly deletes | Expensive, breaks offsets/hash chains/signatures, dangerous |
| **Backup aging** | Document that backups are retained N days and erased data re-appears only if restored, and a **restore procedure that re-applies the erasure ledger** | Pragmatic, widely accepted by regulators when documented | Needs the ledger replay to be tested, not assumed |

A defensible design combines: PII never in the immutable log (tokenized), per-subject crypto-shredding for the
residue, an **erasure ledger** (an append-only record of "subject X erased at time T" with no PII beyond a
salted hash) that restore procedures replay before data goes back into service, and a bounded backup retention
(for example 35 days) stated in the privacy policy. Lab 7 has you design and test exactly this.

### 11.4 Retention, consent and audit logs

* **Retention:** every data class has a TTL and an enforcement mechanism (partition drops, TTL indexes, lifecycle
  rules), tested. "We will delete it eventually" is not a retention policy. Partition tables by time or tenant
  so deletion is `DROP PARTITION` (instant) not `DELETE` (row-by-row, bloats, takes locks).
* **Consent** is data with a lifecycle: `(subject, purpose, granted_at, withdrawn_at, policy_version,
  evidence)`. Check it at *use*, not only at collection; withdrawal must propagate to downstream processing.
* **Audit logs** are for accountability and forensics, and are a different artifact from debug logs. Properties:
  **who** (principal, including impersonator and on-behalf-of), **what** (action, resource, before/after hash or
  diff for sensitive changes), **when** (trusted time), **where** (IP, device, request ID), **outcome**
  (including *denied* attempts); no secrets or full PII payloads; append-only; **tamper-evident**.
  Tamper-evidence by hash chain: each record stores `h_i = H(h_{i-1} || canonical(record_i))`, so altering or
  deleting record `j` invalidates every subsequent hash; periodically anchor the latest hash externally
  (a different account, a WORM store such as object storage with an object-lock/retention mode, or a
  transparency log). Write the audit record in the **same transaction** as the action when possible (otherwise
  a crash between them loses it), or via an outbox (Module 08).

```mermaid
erDiagram
  TENANT ||--o{ TENANT_USER : "has members"
  TENANT ||--o{ API_KEY : "owns"
  TENANT ||--|| TENANT_QUOTA : "limited by"
  TENANT ||--o{ AUDIT_EVENT : "scopes"
  TENANT ||--o{ TENANT_KEY : "encrypted under"
  TENANT_USER ||--o{ AUDIT_EVENT : "acts in"
  API_KEY ||--o{ AUDIT_EVENT : "acts via"
  TENANT {
    uuid id PK
    text slug UK
    text status "active|suspended|pending_deletion|deleted"
    text home_region
    timestamptz delete_after
  }
  TENANT_USER {
    uuid id PK
    uuid tenant_id FK
    citext email
    text role "owner|admin|member"
    text idp_subject
  }
  API_KEY {
    uuid id PK
    uuid tenant_id FK
    text key_prefix UK
    bytea secret_hash
    text[] scopes
    timestamptz expires_at
    timestamptz revoked_at
  }
  TENANT_QUOTA {
    uuid tenant_id PK
    int rate_per_sec
    int burst
    bigint storage_bytes_max
  }
  TENANT_KEY {
    uuid id PK
    uuid tenant_id FK
    int kek_version
    bytea wrapped_dek
    text status "active|retired|destroyed"
  }
  AUDIT_EVENT {
    bigint seq PK
    uuid tenant_id FK
    uuid actor_id
    text action
    text resource
    text outcome
    bytea prev_hash
    bytea hash
    timestamptz at
  }
```

Note the design decision encoded here: `AUDIT_EVENT` has `tenant_id` but **retention conflicts** with tenant
deletion (you need to keep a record that the deletion happened, without the personal data), which is why audit
payloads should be references and hashes, not copies of PII.

## 12. Rust examples

All five snippets were compiled with `rustc --edition 2024` and their assertions pass. They are teaching
devices: where a snippet re-implements a primitive it says so, and production code uses a vetted library.

### 12.1 Constant-time comparison

Comparing a MAC or API-key hash with `==` stops at the first differing byte, so response time leaks how many
leading bytes matched; with enough samples an attacker recovers the secret byte by byte (timing attacks on
HMAC checks have been demonstrated over networks). The fix is to examine every byte and accumulate:

```rust
/// Constant-time equality for secrets of the same length.
/// Runtime depends only on the length, not on where the first difference is.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false; // length is not secret for fixed-size MACs
    }
    let mut diff: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y; // accumulate; never branch on secret data
    }
    // black_box discourages the optimizer from turning this into an early exit
    std::hint::black_box(diff) == 0
}

fn main() {
    assert!(ct_eq(b"secret-mac-0001", b"secret-mac-0001"));
    assert!(!ct_eq(b"secret-mac-0001", b"secret-mac-0002"));
    assert!(!ct_eq(b"short", b"longer"));
    println!("ct_eq ok");
}
```

Caveats: compilers can in principle optimize such code, which is why real libraries (`subtle` in the Rust
ecosystem, `CRYPTO_memcmp` in OpenSSL) use barriers and are tested at the assembly level. The practical rule:
use the library's comparison, and know *why*. Also, comparing **hashes** of secrets (hash the presented
value, then compare) removes most of the timing signal because the attacker cannot control the hash output.

### 12.2 HMAC-signed token verification

The mechanism, end to end: a hand-written SHA-256 (verified against the FIPS known-answer vector for `"abc"`),
HMAC (RFC 2104, verified against RFC 4231 test case 2), and a token whose MAC covers all claims. Note the
order in `verify`: signature first, then parse, then semantic checks (expiry, tenant/audience). A token whose
signature is valid for the **wrong tenant** is rejected: signatures prove authenticity, not applicability.

```rust
// Illustrative only: hand-written SHA-256 + HMAC to show the mechanism.
// In production use a vetted library (e.g. the `ring` or RustCrypto crates).

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(msg: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut data = msg.to_vec();
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&((msg.len() as u64) * 8).to_be_bytes());
    for chunk in data.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e;
            e = d.wrapping_add(t1);
            d = c; c = b; b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(v);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&sha256(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(msg);
    let ih = sha256(&inner);
    let mut outer: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&ih);
    sha256(&outer)
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && std::hint::black_box(a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y))) == 0
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 { return None; }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

#[derive(Debug, PartialEq)]
pub enum TokenError { Malformed, BadSignature, Expired, WrongTenant }

pub struct Claims { pub tenant: String, pub user: String, pub exp: u64 }

/// Token format: "tenant.user.exp.hexmac"; the MAC covers "tenant.user.exp".
pub fn issue(key: &[u8], c: &Claims) -> String {
    let body = format!("{}.{}.{}", c.tenant, c.user, c.exp);
    format!("{body}.{}", hex(&hmac_sha256(key, body.as_bytes())))
}

pub fn verify(key: &[u8], token: &str, now: u64, expect_tenant: &str) -> Result<Claims, TokenError> {
    let (body, mac_hex) = token.rsplit_once('.').ok_or(TokenError::Malformed)?;
    let mac = unhex(mac_hex).ok_or(TokenError::Malformed)?;
    // 1. verify the signature BEFORE trusting any field
    if !ct_eq(&hmac_sha256(key, body.as_bytes()), &mac) {
        return Err(TokenError::BadSignature);
    }
    let parts: Vec<&str> = body.split('.').collect();
    let [tenant, user, exp] = parts[..] else { return Err(TokenError::Malformed) };
    let exp: u64 = exp.parse().map_err(|_| TokenError::Malformed)?;
    // 2. then check semantics: expiry and audience (here: tenant)
    if now >= exp { return Err(TokenError::Expired); }
    if tenant != expect_tenant { return Err(TokenError::WrongTenant); }
    Ok(Claims { tenant: tenant.into(), user: user.into(), exp })
}

fn main() {
    // Known-answer tests (FIPS 180-2 / RFC 4231 case 2)
    assert_eq!(hex(&sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");

    let key = b"server-side-secret-32-bytes-long!";
    let t = issue(key, &Claims { tenant: "acme".into(), user: "u42".into(), exp: 2_000 });
    assert!(verify(key, &t, 1_000, "acme").is_ok());
    assert_eq!(verify(key, &t, 2_000, "acme").err(), Some(TokenError::Expired));
    assert_eq!(verify(key, &t, 1_000, "globex").err(), Some(TokenError::WrongTenant));
    let forged = t.replace("acme", "globex");
    assert_eq!(verify(key, &forged, 1_000, "globex").err(), Some(TokenError::BadSignature));
    println!("hmac token ok");
}
```

What this sketch deliberately omits and a real implementation needs: key IDs for rotation (Section 7), algorithm
agility, a typed claims format, clock-skew leeway, and a revocation story. It also never uses `==` on MACs.

### 12.3 A token bucket per tenant

Integer arithmetic in millitokens avoids floating-point drift; the clock is passed in, which makes the limiter
deterministic and trivially testable (the same trick makes simulation and replay possible). The output shows the
property you will verify with `sdm load` in Lab 4: a noisy tenant is capped at about `burst + rate x time`, and a
quiet tenant is entirely unaffected because buckets are independent.

```rust
use std::collections::HashMap;

/// Token bucket with integer "millitokens" to avoid float drift.
/// rate: tokens per second; burst: bucket capacity in tokens.
#[derive(Debug)]
struct Bucket { milli: u64, last_ms: u64 }

pub struct TenantLimiter {
    rate: u64,
    burst: u64,
    buckets: HashMap<String, Bucket>,
}

impl TenantLimiter {
    pub fn new(rate_per_sec: u64, burst: u64) -> Self {
        Self { rate: rate_per_sec, burst, buckets: HashMap::new() }
    }

    /// Returns Ok(()) if admitted, Err(retry_after_ms) otherwise.
    pub fn check(&mut self, tenant: &str, now_ms: u64, cost: u64) -> Result<(), u64> {
        let cap = self.burst * 1000;
        let b = self.buckets.entry(tenant.to_string())
            .or_insert(Bucket { milli: cap, last_ms: now_ms });
        // refill: rate tokens/s == rate millitokens/ms
        let elapsed = now_ms.saturating_sub(b.last_ms);
        b.milli = (b.milli + elapsed * self.rate).min(cap);
        b.last_ms = now_ms;
        let need = cost * 1000;
        if b.milli >= need {
            b.milli -= need;
            Ok(())
        } else {
            Err((need - b.milli).div_ceil(self.rate)) // ms until enough tokens
        }
    }
}

fn main() {
    let mut l = TenantLimiter::new(10, 20); // 10 req/s, burst 20
    let mut noisy_ok = 0;
    let mut quiet_ok = 0;
    // 1 second: noisy tenant sends 1000 req, quiet tenant sends 5, interleaved
    for i in 0..1000u64 {
        let t = i; // ms
        if l.check("noisy", t, 1).is_ok() { noisy_ok += 1; }
        if i % 200 == 0 && l.check("quiet", t, 1).is_ok() { quiet_ok += 1; }
    }
    println!("noisy admitted {noisy_ok}, quiet admitted {quiet_ok}");
    assert_eq!(quiet_ok, 5);              // quiet tenant is unaffected
    assert!((29..=31).contains(&noisy_ok)); // burst 20 + ~10 refilled
    let retry = l.check("noisy", 1000, 5).err();
    println!("retry_after_ms = {retry:?}");
}
```

Production notes: this is in-process state. For N gateway replicas, either shard tenants to replicas by
consistent hashing so one replica owns each bucket, or store buckets in Redis with a Lua script; and evict idle
buckets (a `HashMap` keyed by attacker-chosen strings is a memory-exhaustion vulnerability if tenant IDs are not
validated against the registry first).

### 12.4 Making cross-tenant access unrepresentable

A repository whose read API *requires* a `TenantId`, and whose `TenantId` can only come from an authenticated
`Principal`. The compiler enforces what a code review would otherwise have to remember. Note that "not yours"
and "does not exist" are indistinguishable to the caller.

```rust
use std::collections::HashMap;

/// A tenant id can only be built from an authenticated principal.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TenantId(String);

pub struct Principal { tenant: TenantId, pub user: String }
impl Principal {
    // In real code this constructor lives in the auth middleware module and is private to it.
    pub fn authenticated(tenant: &str, user: &str) -> Self {
        Self { tenant: TenantId(tenant.into()), user: user.into() }
    }
    pub fn tenant(&self) -> &TenantId { &self.tenant }
}

#[derive(Debug, Clone)]
pub struct Invoice { pub id: u64, pub amount_cents: i64 }

#[derive(Default)]
pub struct InvoiceStore { rows: HashMap<(TenantId, u64), Invoice> }

impl InvoiceStore {
    pub fn insert(&mut self, t: &TenantId, inv: Invoice) { self.rows.insert((t.clone(), inv.id), inv); }
    /// There is no `get(id)` without a tenant. The API makes IDOR unrepresentable.
    /// Returns None for "not yours" and "does not exist" alike (no enumeration oracle).
    pub fn get(&self, t: &TenantId, id: u64) -> Option<&Invoice> { self.rows.get(&(t.clone(), id)) }
}

fn main() {
    let mut s = InvoiceStore::default();
    let acme = Principal::authenticated("acme", "alice");
    let globex = Principal::authenticated("globex", "mallory");
    s.insert(acme.tenant(), Invoice { id: 7, amount_cents: 12_500 });
    assert!(s.get(acme.tenant(), 7).is_some());
    assert!(s.get(globex.tenant(), 7).is_none()); // same response as a missing id
    assert!(s.get(globex.tenant(), 999).is_none());
    println!("scoped ok");
}
```

The same idea in SQL is RLS (Section 5.4); in a typed language it is a newtype. Both move the invariant from
convention to mechanism.

### 12.5 Envelope encryption as types (illustrative, toy cipher)

The XOR "cipher" and counter-based "random" keys here are **not secure** and exist only so the program is
std-only. What matters is the structure: a `Kms` trait that exposes only generate and unwrap, a per-tenant KEK,
a per-object DEK stored wrapped, an encryption context that binds ciphertext to a tenant, and KEK rotation that
keeps old versions readable.

```rust
// ILLUSTRATIVE ONLY. The "cipher" below is a XOR toy so the example is std-only.
// It is NOT secure. The point is the shape of envelope encryption, not the cipher.
use std::collections::HashMap;

type KeyId = String;

/// What the KMS exposes. The master key never leaves it.
trait Kms {
    fn generate_data_key(&mut self, kek: &KeyId) -> Result<(Vec<u8>, WrappedKey), String>;
    fn unwrap(&self, wrapped: &WrappedKey, context: &str) -> Result<Vec<u8>, String>;
}

#[derive(Clone, Debug)]
struct WrappedKey { kek_id: KeyId, kek_version: u32, blob: Vec<u8>, context: String }

/// What is stored in the database next to the row.
#[derive(Debug)]
struct Sealed { wrapped_dek: WrappedKey, ciphertext: Vec<u8> }

struct FakeKms { keks: HashMap<(KeyId, u32), [u8; 16]>, current: HashMap<KeyId, u32>, ctr: u8 }

impl FakeKms {
    fn new() -> Self { Self { keks: HashMap::new(), current: HashMap::new(), ctr: 0 } }
    fn create_kek(&mut self, id: &str) {
        self.keks.insert((id.into(), 1), [0xA5; 16]);
        self.current.insert(id.into(), 1);
    }
    fn rotate(&mut self, id: &str) {
        let v = self.current[id] + 1;
        self.keks.insert((id.into(), v), [0xA5 ^ v as u8; 16]);
        self.current.insert(id.into(), v);
    }
}

fn xor(data: &[u8], key: &[u8]) -> Vec<u8> {
    data.iter().enumerate().map(|(i, b)| b ^ key[i % key.len()]).collect()
}

impl Kms for FakeKms {
    fn generate_data_key(&mut self, kek: &KeyId) -> Result<(Vec<u8>, WrappedKey), String> {
        let v = *self.current.get(kek).ok_or("no such kek")?;
        self.ctr = self.ctr.wrapping_add(1);
        let dek = vec![self.ctr; 16]; // a real KMS uses a CSPRNG
        let k = self.keks[&(kek.clone(), v)];
        let blob = xor(&dek, &k);
        Ok((dek, WrappedKey { kek_id: kek.clone(), kek_version: v, blob, context: String::new() }))
    }
    fn unwrap(&self, w: &WrappedKey, context: &str) -> Result<Vec<u8>, String> {
        // Real KMS binds `context` as AEAD associated data; mismatch => failure.
        if w.context != context { return Err("encryption context mismatch".into()); }
        let k = self.keks.get(&(w.kek_id.clone(), w.kek_version)).ok_or("kek version gone")?;
        Ok(xor(&w.blob, k))
    }
}

fn seal(kms: &mut impl Kms, tenant: &str, plaintext: &[u8]) -> Result<Sealed, String> {
    let kek: KeyId = format!("tenant/{tenant}");              // per-tenant KEK
    let (dek, mut wrapped) = kms.generate_data_key(&kek)?;    // fresh DEK per object
    wrapped.context = format!("tenant={tenant}");             // bind ciphertext to tenant
    let ciphertext = xor(plaintext, &dek);                    // local, fast, bulk crypto
    // `dek` is dropped here; a real implementation zeroizes it.
    Ok(Sealed { wrapped_dek: wrapped, ciphertext })
}

fn open(kms: &impl Kms, tenant: &str, s: &Sealed) -> Result<Vec<u8>, String> {
    let dek = kms.unwrap(&s.wrapped_dek, &format!("tenant={tenant}"))?; // KMS call, audited
    Ok(xor(&s.ciphertext, &dek))
}

fn main() {
    let mut kms = FakeKms::new();
    kms.create_kek("tenant/acme");
    kms.create_kek("tenant/globex");
    let s = seal(&mut kms, "acme", b"ssn=123-45-6789").unwrap();
    assert_eq!(open(&kms, "acme", &s).unwrap(), b"ssn=123-45-6789");
    // Confused-deputy defence: another tenant's context cannot open it.
    assert!(open(&kms, "globex", &s).is_err());
    // KEK rotation: old DEKs still unwrap (old version retained); new objects use v2.
    kms.rotate("tenant/acme");
    assert_eq!(open(&kms, "acme", &s).unwrap(), b"ssn=123-45-6789");
    let s2 = seal(&mut kms, "acme", b"x").unwrap();
    assert_eq!(s2.wrapped_dek.kek_version, 2);
    println!("envelope ok");
}
```

Exercise: add a `kek_version` rewrap operation that migrates a `Sealed` value to the newest KEK without touching
`ciphertext`; then add a `destroy_kek` that makes every `Sealed` for that tenant unopenable (crypto-shredding).

## 13. Supply chain, secure defaults, SDLC and incident response

### 13.1 Supply chain basics

Your attack surface includes everything you run but did not write, and everything that builds it.

* **Dependencies:** pin exact versions with lockfiles and verify hashes; use an internal proxy/mirror; review
  new and updated dependencies (a 3-line package may pull 300 transitive ones); watch for **typosquatting**
  and **dependency confusion** (an internal package name that also exists on the public registry, where the
  public one wins). Remove what you do not use.
* **SBOM** (software bill of materials, in SPDX or CycloneDX format): the answer to "are we affected by
  CVE-X" in minutes, not days, which is what Log4Shell response demanded.
* **Build integrity:** hermetic, reproducible builds where possible; signed artifacts (Sigstore/cosign);
  provenance attestations; the SLSA framework defines graduated levels of build integrity. Ephemeral CI runners
  and short-lived OIDC credentials instead of long-lived deploy keys; protect the CI config as production code
  (it is: it can deploy to production).
* **Containers:** minimal base images (fewer packages, fewer CVEs), non-root user, read-only root filesystem,
  dropped capabilities, no secrets in layers.
* **Patch SLA as a measurable:** for example critical internet-exposed CVEs within 72 hours, high within 14
  days, with exceptions logged. Equifax is the case against "we will get to it".

### 13.2 Secure defaults

The best security control is the one nobody must remember to enable: new tables created with RLS on; new
endpoints denied until a policy is attached; buckets private; TLS only; cookies `HttpOnly; Secure; SameSite`;
least-privilege service accounts generated from templates; timeouts and size limits on every server and client;
errors that expose a correlation ID, not a stack trace; feature flags default off; debug endpoints absent
from production builds. Encode them in frameworks and templates ("paved road") so that deviating requires
effort and review.

### 13.3 Security in the SDLC

| Stage | Practice | Notes |
|---|---|---|
| Design | Threat model for any new boundary, data class, or auth change | Output is a short doc plus tickets; time-box to 1-2 hours for a typical feature |
| Code | Review checklist for authN/authZ/input handling; pre-commit secret scan; typed tenant scoping | Reviewers need authority to block |
| Build | SAST, dependency scan, license check, SBOM, signed artifact | Gate on new high/critical; triage the backlog separately |
| Test | Isolation tests (cross-tenant must fail), fuzzing for parsers, DAST against staging, abuse-case tests | Make the cross-tenant test suite a required CI check |
| Deploy | Progressive rollout, config scanning (open buckets, wide IAM), immutable infrastructure | |
| Operate | Audit logs, anomaly alerts, patch SLA, key rotation drills, backup restore tests | |
| Respond | Runbooks, on-call, post-incident reviews | Section 13.4 |
| External | Bug bounty / `security.txt` disclosure channel; periodic penetration tests | Pen tests find what you did not think of; they do not replace design review |

### 13.4 Incident response

Follow the lifecycle in NIST SP 800-61: **preparation, detection and analysis, containment/eradication/recovery,
post-incident activity**. The engineering substance:

* **Prepare:** an asset and data inventory; centralized, tamper-resistant logs retained long enough (months);
  break-glass accounts that are monitored; pre-agreed roles (incident commander, communications, scribe);
  contact lists for legal and regulators (the 72-hour GDPR clock starts at *awareness*).
* **Detect:** alerts on **impossible-to-be-legitimate** events: login from two continents within minutes, a
  KMS decrypt spike, access to the metadata service from an application container, mass export, privilege
  grants outside change windows, a canary credential (honeytoken) being used.
* **Contain:** revoke sessions and tokens, rotate the leaked credential (using the *emergency* path from
  Section 7), isolate hosts (network quarantine, not shutdown, so that memory and disk state remain for
  forensics), block indicators at the edge.
* **Scope:** use audit logs to answer *what was accessed, by whom, for how long*. This is where per-tenant keys
  and tenant-scoped audit logs pay off: the answer can be "tenants A and B, these tables" rather than "we cannot
  rule anything out". Inability to scope forces you to notify everyone.
* **Eradicate and recover:** remove the root cause (not just the symptom), rebuild from known-good images,
  restore from backups taken before compromise, and watch for re-entry.
* **Learn:** blameless review with concrete corrective actions, tracked to completion.

**Key-compromise drill, as a time budget.** If the JWT signing key leaks: T+0 declare; T+15 min new key `v2`
deployed as signer and `v1` removed from verification (accepting that all sessions die, an outage you chose);
T+1 h forced re-auth complete, audit-log query for forged-token use (tokens whose claims are inconsistent with
the session store); T+24 h root cause of the leak. If you do not know your numbers for this, you have not
practiced it.

## 14. Trade-offs summary

| Decision | Option A | Option B | Rule of thumb |
|---|---|---|---|
| Tenancy model | Pool + RLS | Database/silo per tenant | Pool until a contract or a noisy tenant demands more; keep the mapping as data |
| Session vs token | Opaque session | Signed token | Sessions for browsers; short-lived tokens between services |
| Authorization | Central PDP | Local library | Central for ReBAC and audit; local for latency; always fail closed |
| Encryption granularity | Per-tenant DEKs/KEKs | One key per service | Per tenant for sensitive or enterprise data; cache DEKs; measure KMS cost |
| Rate limiting | Local in-process | Distributed (Redis) | Local plus consistent routing first; distributed when you need exact global limits |
| Erasure | Crypto-shredding | Physical delete everywhere | Crypto-shredding for immutable stores and backups; physical delete for the primary |
| Password hashing cost | Higher params | Login capacity | Tune to about 50-250 ms per hash and provision for it; do not trade it away without rate limits |
| DDoS | Absorb at CDN | Scale origin | Absorb at the edge; origin scaling cannot win an arms race |

## 15. Failure modes and how they present

| Failure | Symptoms | Root causes | Mitigation |
|---|---|---|---|
| Cross-tenant data exposure | Support ticket "I see someone else's data"; 200s for object IDs from other tenants | Missing scope, session-level `SET` under a pooler, shared cache key | Typed scoping, RLS with `SET LOCAL`, namespaced keys, isolation tests in CI |
| Login outage with no attack | p99 login latency up, CPU 100% in hashing, other endpoints starve | Hash cost too high versus concurrency; no queue bound | Bounded worker pool, rate limit before hashing, separate login service |
| Mass token invalidation | Everyone logged out; 401 spike after deploy | Rotated signing key without overlap | Dual-key verification window |
| KMS dependency outage | Writes failing, decrypt errors, elevated latency | No DEK caching, KMS regional impact, throttling | DEK cache with TTL, retry with jitter, multi-region keys, degraded read-only mode |
| Fail-open authorization | After policy service outage, access "works" | Error handler returns allow | Fail closed; chaos test the PDP being down |
| Noisy neighbor | All tenants' p99 up while one tenant's RPS 20x | No per-tenant limit/queue | Section 10.2 mechanisms; per-tenant dashboards |
| Rotation break | Intermittent failures for a subset of consumers | Consumers cached the old secret longer than the overlap | Overlap at least max cache TTL plus skew; canary rotate |
| Audit log gap | Cannot reconstruct an incident | Async logging dropped on crash; logs on the compromised host | Same-transaction or outbox writes; ship off-host immediately; hash chain |
| Erasure incomplete | DSAR re-surfaces data from a restored backup or a search index | Unlisted copy; no ledger replay | Data map, ledger, restore runbook |
| Retry storm during DDoS | Load grows after mitigation starts | Clients retry 429/503 aggressively | `Retry-After`, jittered exponential backoff, client-side budgets |

## 16. Real-world references (certain to exist)

* Google, **Zanzibar** (Pang et al., USENIX ATC 2019): relation tuples, zookies, the new enemy problem.
* **OWASP** Top 10, Application Security Verification Standard (ASVS), Cheat Sheet Series (Password Storage,
  Authentication, Session Management, Authorization, Multi-Tenant, SSRF Prevention).
* **NIST SP 800-63B** (Digital Identity Guidelines: authentication), **SP 800-61** (Incident Handling),
  **SP 800-38D** (GCM), **SP 800-57** (Key Management).
* RFCs: 6749 (OAuth 2.0), 7636 (PKCE), 8725 (JWT BCP), 9700 (OAuth security BCP), 6238 (TOTP), 8446 (TLS 1.3),
  9106 (Argon2), 2104 (HMAC), 4231 (HMAC test vectors), 7644 (SCIM).
* AWS **Builder's Library**: "Workload isolation using shuffle-sharding"; AWS SaaS tenant-isolation guidance
  (silo, pool, bridge).
* PostgreSQL documentation: "Row Security Policies".
* **Biryukov, Dinu, Khovratovich**, "Argon2: the memory-hard function for password hashing" (2016).
* **Shostack**, *Threat Modeling: Designing for Security* (2014).
* **Capital One 2019** incident: U.S. DOJ and company disclosures; **Log4Shell** CVE-2021-44228; **xz**
  CVE-2024-3094.

## 17. Day-by-day plan (8 days, 1.5-3 h each)

| Day | Focus | Do | Done when |
|---|---|---|---|
| 1 | Threat modeling | Read Sections 1-3. Do **Lab 1** (threat-model the provided design: DFD, STRIDE table, top-10 ranked threats, mitigations as tests). | You have a DFD with trust boundaries and at least 10 triaged threats, each with a test or alert. |
| 2 | Authentication | Read Section 4 and 12.1-12.2. Do **Lab 3** (measure Argon2id/bcrypt/PBKDF2 cost; size login capacity). Start **Lab 2**. | You can state the per-hash latency and memory on your machine and the resulting max logins/s. |
| 3 | Attack the vulnerable API | Finish **Lab 2** (exploit IDOR, enumeration, missing rate limit against the vulnerable HTTP spec), then fix each and re-run your exploit scripts to prove failure. | Each exploit works before the fix and fails after, with evidence. |
| 4 | Authorization and RLS | Read Section 5 and 12.4. Do **Lab 5** (Postgres RLS, pooler leak demonstration). Attempt `drills.md` authorization drills. | Cross-tenant query returns zero rows; you reproduced the `SET` leak under transaction pooling and fixed it with `SET LOCAL`. |
| 5 | Noisy neighbor and abuse | Read Sections 9-10 and 12.3. Do **Lab 4** (per-tenant limiting; prove isolation with `sdm load`). | Quiet tenant p99 flat while noisy tenant is throttled to its entitlement; numbers recorded. |
| 6 | Encryption, secrets, DDoS | Read Sections 7-8 and 12.5. Do **Lab 6** (envelope encryption, rotation, crypto-shred) and **Lab 8** (DDoS tabletop and LB mitigation). | Rotation with zero failed verifications; flood mitigated at the LB with measured before/after. |
| 7 | Privacy | Read Section 11. Do **Lab 7** (GDPR erasure design over logs and backups). Start `project.md`: write the threat model and data model. | Erasure runbook with a tested ledger-replay step. |
| 8 | Project and review | Build/finish the `project.md` control plane: isolation tests, quotas, audit log, encryption design; run the red-team checklist against it; complete the design doc (`templates/design-doc.md`). Finish `drills.md`; take `review.md`. | All cross-tenant tests fail closed; red-team checklist executed with findings fixed or accepted in writing. |

The project spans more than one sitting; budget two extra sessions if needed. The ROADMAP weeks give this
module about six half-days; days 1-8 above fit eight shorter sessions.

## 18. Anti-patterns and interview traps

Anti-patterns:

* **Security by obscurity:** "nobody will guess the URL/UUID". IDs are identifiers, not credentials.
* **Client-side enforcement:** hiding a button is UX; the server must enforce.
* **A single shared secret/key for everything** and the **admin API key in CI** that never rotates.
* **Rolling your own crypto or token format**, including "just base64 it" and unsalted fast hashes.
* **Trusting the internal network**: flat east-west with no auth is a breach multiplier.
* **Authorization only at the gateway**, with internal services trusting any caller.
* **Fail-open** on policy or limiter errors; **lockout as the only brute-force defence** (a DoS on victims).
* **Verbose errors** (stack traces, SQL, "user not found" vs "wrong password").
* **Logging secrets or full PII** "for debugging", then shipping them to a third-party log vendor.
* **Soft-delete that never hard-deletes**, and backups nobody can erase or restore.
* **Per-IP-only rate limits**, and limits keyed on client-supplied headers.
* **Global singleton resources** (one connection pool, one queue, one cache) in a multi-tenant system.
* **"We will add multi-tenancy later."** Retrofitting `tenant_id` into every table, key, cache and queue is
  among the most expensive migrations in SaaS.

Interview traps and what a strong answer includes:

* *"Design authentication for X."* Do not stop at "use JWT". State session vs token and why, token lifetime and
  revocation, refresh rotation with reuse detection, MFA and recovery, rate limiting before hashing, and
  what happens when the IdP is down.
* *"How do you isolate tenants?"* Offer the spectrum (pool/schema/database/silo), pick by tenant size and
  contract, then add defence in depth: typed scoping, RLS, per-tenant keys, per-tenant limits, cell placement,
  isolation tests. Mention noisy neighbors, not only data leaks.
* *"A customer says they saw another customer's data."* Contain first (feature flag or revoke), preserve evidence,
  scope with audit logs, then root-cause; mention caches, pooled connections and background jobs, not just SQL.
* *"Implement the right to be forgotten with Kafka and backups."* Tokenize PII out of the log, crypto-shred the
  rest, erasure ledger, bounded backup retention.
* *"Handle a DDoS."* Classify the layer, absorb at the edge, shed by priority, protect the origin's address,
  per-cost rate limits, runbook and communications.

## 19. Further reading

* Ross Anderson, *Security Engineering* (3rd ed., 2020): the broad reference; read the chapters on
  access control, protocols, and the economics of security.
* Adam Shostack, *Threat Modeling: Designing for Security* (2014).
* Martin Kleppmann, *Designing Data-Intensive Applications* (2017): consistency material underpinning Zanzibar's
  zookies and the erasure-in-logs problem.
* Betsy Beyer et al., *Site Reliability Engineering* (Google, 2016) and *Building Secure and Reliable Systems*
  (Google, 2020): security and reliability as one discipline.
* Alex Xu, *System Design Interview* vol. 1 (2020): rate limiter chapter, as an interview-level baseline.
* Niels Ferguson, Bruce Schneier, Tadayoshi Kohno, *Cryptography Engineering* (2010): why you should not roll
  your own.
* Jean-Philippe Aumasson, *Serious Cryptography* (2017; 2nd ed. 2024).
* Ivan Ristic, *Bulletproof TLS and PKI* (2nd ed., 2015).
* Dafydd Stuttard and Marcus Pinto, *The Web Application Hacker's Handbook* (2nd ed., 2011): for the offensive
  mindset used in Lab 2 and the red-team checklist.
* Original papers: Pang et al., *Zanzibar* (ATC 2019); Biryukov et al., *Argon2* (2016); Provos and Mazieres,
  "A Future-Adaptable Password Scheme" (bcrypt, USENIX 1999).
