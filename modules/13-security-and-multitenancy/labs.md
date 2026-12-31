# Module 13 labs: Security, privacy and multi-tenancy

Ten labs. Labs 1-8 follow the numbering in `README.md` section 17; labs 9 (a tamper-evident audit log) and 10 (SSRF, webhook replay and token tampering) complete the module. Labs 1 and 3 are mostly paper and measurement; labs 2, 4 and 10 attack and then fix a deliberately vulnerable API; labs 5, 6, 7 and 9 are PostgreSQL labs; lab 8 uses HAProxy and `sdm`.

Every lab has a falsifiable expectation and a **Break it** step. Numbers marked "hardware-dependent" move with your CPU and Docker VM; check the shape and the ratios and record your own values in a lab notebook (date, commands, seeds, raw output, verdict).

**Ethics and safety.** Everything you attack here is a program you started on `127.0.0.1` for this purpose. The vulnerable API listens only on localhost, its "secrets" and "cloud credentials" are fake, and the techniques are not to be pointed at anything you do not own and have not been explicitly authorized to test.

**Language policy.** The exercises are specified by HTTP, SQL, CLI and files. `support/vuln_api.py` (Python 3, standard library only) is a convenience so the exploits have a target. If you prefer, implement the behavior in the table below in any language; the exploit commands are `curl`, `jq`, `openssl`, `psql` and `sdm`.

---

## 0. Common setup (do once)

```sh
cd system-design-mastery                                   # repo root
(cd tools && cargo build --release) && export PATH="$PWD/tools/target/release:$PATH"
export M13=$PWD/modules/13-security-and-multitenancy/support
export W=$HOME/sdm-m13 && mkdir -p $W
docker compose -f infra/compose/postgres.yml up -d --wait     # PostgreSQL 16 on :5432, user/db/password app (a SUPERUSER)
pg()  { docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }
pgi() { docker compose -f infra/compose/postgres.yml exec postgres psql -U app -d app; }

# The vulnerable API (labs 2, 3, 4, 8, 10). Start with every hole open; labs tell you which FIX flags to add.
A=http://127.0.0.1:8101
start() { pkill -f vuln_api.py; sleep 1; (PORT=8101 FIX="$1" SCRYPT_N="${2:-16384}" python3 $M13/vuln_api.py > $W/api.log 2>&1 &); sdm util wait-http $A/health --timeout 30s; }
login() { curl -s -XPOST $A/login -d "{\"tenant\":\"$1\",\"user\":\"$2\",\"password\":\"$3\"}"; }   # prints JSON
tok()   { login "$1" "$2" "$3" | jq -r .token; }
start ""
```

The docker-based labs may conflict with another stack already bound to port 5432; stop it first (`docker ps`).

The vulnerable API (all JSON; `Authorization: Bearer <token>` on everything except `/login`, `/health`, `/webhook`):

| Endpoint | Behavior (open version) | FIX flag that closes it |
|---|---|---|
| `POST /login` `{tenant,user,password}` | scrypt password check (16 MiB per hash, about 35 ms); returns a token `tenant.user.role.exp.hmac`; unknown user returns `unknown user` immediately (0.7 ms), wrong password returns `bad password` (about 35 ms); no rate limit | `enum` (uniform error and dummy hash), `rate` (per-account 5/min and per-IP 100/min token buckets before hashing) |
| `GET /invoices`, `GET /invoices/{id}` | list own tenant; get by sequential integer id **without a tenant check** (acme: 1-5, globex: 101-105); 404 only if the id does not exist | `idor` (scope by token tenant; 404 for both cases) |
| `PATCH /me` | merges the whole JSON body onto the user record, so `{"role":"admin"}` works | `mass` (allow-list `display`) |
| `GET /admin/users` | admins only (role read from the live user record) | n/a |
| `GET /export` | 50 ms of work from a shared pool of 8 workers, wait up to 3 s then 503 | `tenantlimit` (per-tenant token bucket 20/s burst 40, per-tenant concurrency cap 5) |
| `POST /fetch` `{url}` | fetches any URL server-side, returns the first 2 KB (a "metadata service" with fake credentials listens on `127.0.0.1:9169`) | `ssrf` |
| `POST /webhook` | HMAC-SHA256 over the body in `X-Signature: sha256=...`; a valid event credits the tenant; no timestamp, no duplicate check | `replay` |
| `GET /credits` | the tenant's credit balance | n/a |

`FIX=all` closes everything. Test users: `acme/alice` (admin, `correct-horse-1`), `acme/bob` (member, `battery-staple-2`), `globex/carol` (admin, `tr0ub4dor-3`), `globex/mallory` (member, `hunter2-hunter2`). **Mallory is the attacker**: an authenticated member of the *other* tenant.

Global cleanup:

```sh
pkill -f vuln_api.py; docker rm -f m13pgb m13hap 2>/dev/null
docker compose -f infra/compose/postgres.yml down -v
```

---

## Lab 1: Threat-model a design (paper)

### Goal

Produce a data-flow diagram with trust boundaries, a STRIDE table, a ranked top-10, and for each mitigation the test, alert or runbook step that proves it. The design below has **planted flaws**; part of the grade is how many you find before opening the answer key.

### Setup

The system, "Parcelwise" (a multi-tenant shipping-label SaaS):

```mermaid
flowchart LR
  subgraph Internet
    B[Browser SPA]
    PP[Payment provider]
  end
  subgraph Edge
    CDN[CDN + WAF]
    LB[Load balancer, TLS terminates here]
  end
  subgraph App
    API[API service, stateless]
    ADM[Admin console, same host, path /admin]
    W[Label worker]
    IMP[Import-from-URL fetcher]
  end
  subgraph Data
    PG[(Postgres, shared tables with tenant_id)]
    R[(Redis cache)]
    S3[(Object store: labels bucket)]
    Q[(Queue)]
    LOG[(Third-party log vendor)]
  end
  B --> CDN --> LB --> API
  B --> ADM
  PP -->|webhook| LB
  API --> PG
  API --> R
  API --> Q --> W --> S3
  API --> IMP
  API --> LOG
```

Design decisions as written in the design doc:

1. Login with email and password; passwords stored as `SHA-256(salt + password)`, salt per user.
2. After login the API issues a JWT (HS256) valid for 30 days, kept in `localStorage`; the HS256 secret is one environment variable shared by every service and by the admin console. The admin console trusts the `role` claim.
3. The API connects to Postgres as the `postgres` superuser. Every query is written with `WHERE tenant_id = $1` by hand.
4. Cache keys are `invoice:{id}`. Labels are written to `s3://labels-prod/{label_id}.pdf` with a public-read ACL "so customers can share links"; `label_id` is a sequential integer.
5. The label worker runs with one IAM role that can read and write the whole bucket.
6. "Import from URL" fetches a customer-supplied URL from the API subnet to attach a logo.
7. The payment webhook is authenticated by comparing `X-Signature` with the computed HMAC using `==`; events are applied whenever the signature is valid.
8. Rate limiting is per client IP taken from the first `X-Forwarded-For` value, 300 requests per minute, on `/login` only.
9. TLS terminates at the load balancer; inside the VPC traffic is plain HTTP. All services call each other without authentication ("the VPC is private").
10. Request and response bodies are logged at INFO and shipped to a third-party log vendor, retained for 2 years.
11. Tenant deletion sets `deleted = true`. Nightly Postgres backups are kept forever, unencrypted, in a bucket the data team can read.
12. Support staff can "impersonate" any user; the action is not logged separately. Nobody has rotated the JWT secret since launch.

### Tasks

1. Redraw the DFD with the trust boundaries and mark every flow that crosses one. Count elements and boundary crossings.
2. Apply STRIDE to every boundary-crossing flow and every store. Aim for 40 or more candidate threats; keep them as a table (ID, element, STRIDE letter, threat, likelihood H/M/L, impact H/M/L).
3. Rank your top 10. For each, choose *mitigate, eliminate, transfer or accept* and name the owner for any "accept".
4. For each of the 10, write the **validation**: the automated test, the alert, or the runbook step that would prove it holds (a mitigation without validation is a hope).
5. Write three abuse cases (hostile user stories) and one attack tree for the root "read another tenant's labels", with a cost estimate (low/medium/high) and detectability on each leaf.
6. Only then open the answer key and score yourself.

<details><summary>Answer key: the planted flaws</summary>

| # | Flaw | STRIDE | Why it matters | Mitigation and validation |
|---|---|---|---|---|
| 1 | Fast salted SHA-256 for passwords | I | A DB leak is a credential leak; GPUs do 10^9 to 10^10 SHA-256 per second | Argon2id (or scrypt/bcrypt) with PHC strings and upgrade-on-login; test: stored hashes start with `$argon2id$` |
| 2 | 30-day JWT in `localStorage`, no revocation | S, I | XSS exfiltrates it; stolen token valid for a month | 5-15 minute access tokens, rotating refresh with reuse detection, HttpOnly cookie; test: expired and reused refresh rejected |
| 3 | One shared HS256 secret across services and console | S, E | Any service compromise forges any token, including admin | Asymmetric keys (RS/ES/EdDSA) with per-service verification-only keys, `kid`-based rotation; test: token signed with a verifier's key rejected |
| 4 | Admin console trusts the `role` claim on the same host | E | Forged or confused token is instant admin; shared origin shares XSS blast radius | Separate origin, step-up MFA, policy check against live data; test: member token on `/admin` is 403 |
| 5 | Superuser DB connection + hand-written `WHERE tenant_id` | I, E | One missing clause is a cross-tenant breach and the app can do anything | Non-superuser role, RLS with `FORCE`, typed tenant scoping; test: cross-tenant query returns zero rows (lab 5) |
| 6 | Cache key `invoice:{id}` not namespaced | I | Tenant B reads tenant A's cached invoice | `t:{tenant}:invoice:{id}`; test: two tenants, same id |
| 7 | Public-read bucket with sequential label ids | I | Enumeration of every customer's labels | Private bucket, per-tenant prefix, short-lived signed URLs, random ids; test: unauthenticated GET is 403 |
| 8 | Worker IAM role spans all tenants (confused deputy) | E | A job for tenant A can write tenant B's prefix | Per-job scoped credentials or a path check against the job's tenant; test: job for A cannot touch B |
| 9 | Server-side URL import | I, E | SSRF reaches the metadata service and internal admin endpoints | Egress proxy and allow-list, block link-local/private ranges, no redirects, IMDSv2 (lab 10) |
| 10 | Webhook compared with `==`, no timestamp, no event id | S, T | Timing leak; captured events replay for free credits | `constant-time` compare, signed timestamp, event-id dedupe (lab 10) |
| 11 | Rate limit only on `/login`, keyed on client-supplied `X-Forwarded-For` | D | Attacker rotates the header; other endpoints unlimited | Key on your own edge's appended address, per-account and per-tenant limits, cost-aware (lab 4) |
| 12 | Plain HTTP and no service authentication inside the VPC | S, I | Any foothold reads and forges internal calls | mTLS with short-lived workload certs, propagate user context; test: unauthenticated internal call refused |
| 13 | Bodies logged and shipped to a third party for 2 years | I | PII and tokens in a vendor you do not control | Allow-list logging, redaction, retention days not years; test: grep logs for tokens (module 12 lab 9) |
| 14 | Soft delete and forever-unencrypted backups | I | No real erasure, backup is the soft target | Crypto-shredding with per-tenant keys, encrypted backups, bounded retention, ledger replay (lab 7) |
| 15 | Impersonation without audit | R | Support abuse is undetectable and deniable | Separate audit event with actor and on-behalf-of, approval, tamper-evident log (lab 9) |
| 16 | No secret rotation, one login-only limiter | E, D | A leaked key is valid forever | Rotation drill with dual-key overlap (lab 6) |

A typical full DFD with 12 elements and about 10 boundary crossings yields 40-80 candidate threats of which perhaps 10-15 matter; the skill is triage. Scoring: 12 or more of the 16 found is strong; fewer than 8 means re-read README sections 3 and 5.
</details>

### What to measure

Number of elements, boundary crossings and candidate threats; flaws found before and after the key; the fraction of your top 10 that have an automated validation.

### Expected observations

You will find the obvious ones (passwords, shared secret, superuser, public bucket) quickly and the structural ones (confused-deputy worker, cache key, impersonation, XFF-keyed limiter) late. Expect 8-12 of 16 on a first pass.

### Break it

Pick your top-ranked mitigation and write the **attack that defeats it** if implemented naively (for example, "tenant-scoped signed URLs" defeated by a URL that never expires; "per-IP limit" defeated by IPv6 /64 rotation). Add that to the validation.

### Reflection

1. Which of the 16 would a code scanner find, and which only a threat model? 2. Which mitigation removes a *class* of bug (structural) rather than one instance? 3. Which "accept" would you sign your name to? 4. Where did you assume the network is trusted?

### Cleanup

None.

---

## Lab 2: Attack the vulnerable API, then fix it

### Goal

Exploit enumeration, brute force, IDOR, mass assignment and the missing tenant checks against the open API, write each exploit as a script that prints evidence, then enable the fixes one at a time and prove each exploit now fails.

### Setup

`start ""` (all holes open). Create `$W/exploits/` for your scripts.

### Tasks

1. **Account enumeration.** For usernames `alice bob carol dave erin`, call `/login` with a wrong password and record the message and `curl -w '%{time_total}'`. Which users exist, and how do you know even if the message were uniform?
2. **Brute force without a limit.** Against `acme/alice` run a 12-candidate password list in a shell loop with the right password at position 7. Record the attempts needed and the elapsed time; then measure raw guess throughput with `sdm load` (a constant wrong-password body file, `--rps 50 --duration 10s`).
3. **IDOR.** As `globex/mallory`, read acme's invoices 1-5 by id, then walk ids 1-200 and count how many return 200. Also try an id that does not exist. Explain what the difference between "404" and "200" gives an attacker.
4. **Mass assignment.** As `acme/bob` (member), call `GET /admin/users` (403), then `PATCH /me` with `{"role":"admin"}`, then `GET /admin/users` again.
5. Write each of the four as a script that exits non-zero if the exploit **succeeds**, so that it becomes a regression test. Run them all now (all fail the test, i.e. the system is vulnerable).
6. Restart with `FIX=enum` and rerun script 1; then `FIX=enum,rate` for script 2; `FIX=enum,rate,idor` for 3; `FIX=all` for 4. After each, record the evidence that the exploit fails.
7. Read the code of the fixes in `vuln_api.py` (search for `"idor" in FIX`, `"mass" in FIX`) and port the logic you would use in your own stack. Which fix is structural (cannot be forgotten) and which relies on convention?

### What to measure

Login latency for known versus unknown users; attempts until success; invoices exfiltrated; time to exfiltrate; status codes before and after each fix.

### Expected observations

* Task 1: known user with wrong password returns `bad password` in about 30-60 ms; unknown user returns `unknown user` in about 0.5-1 ms (a roughly 40-70x gap). After `enum` both return `invalid credentials` in the same time band (about 30-60 ms), because unknown users now get a dummy hash.
* Task 2: success at attempt 7, within a second or two. With `rate`, attempts 1-5 (counting earlier failures) are allowed and from the 6th the API returns **429** with `Retry-After`, without hashing (fast, about 1 ms).
* Task 3: ids 1-5 and 101-105 exist; mallory reads acme's 1-5 (**200**), and of ids 1-200 exactly 10 return 200 and the rest 404; the status code reveals which ids exist in the other tenant (an enumeration oracle) even before the data leaks. With `idor`, all of 1-5 return **404** identical to nonexistent ids.
* Task 4: 403, then the PATCH echoes `"role":"admin"`, then the admin listing succeeds. With `mass`, the PATCH ignores `role` and the listing stays 403.

### Break it

With `FIX=all` try to defeat each fix: (a) vary the case of the username (`Alice`, `ALICE`) and tenant to dodge the per-account bucket (the API lowercases; a naive one would not: verify that yours does); (b) rotate the `X-Forwarded-For` header against the per-IP limit (the reference keys on the socket address, so it is unaffected: why is that the right choice only when there is no proxy in front, and what changes behind a load balancer?); (c) send `{"role":"admin","display":"x"}` and `{"Role":"admin"}`; (d) try `/invoices/3/` and `/invoices/%33`. Record which hold.

### Reflection

1. Which fixes are a structural change to the data path and which are a check someone must remember? 2. Why return 404 rather than 403 for another tenant's object? 3. A lockout after 5 failures also stops the attacker: what new attack does it create, and why did the fix use a limiter with progressive refill instead? 4. What would a code review have had to *know* to catch the IDOR?

### Cleanup

`start ""` for the next lab, or `pkill -f vuln_api.py`.

---

## Lab 3: Password hashing cost and login capacity

### Goal

Quantify why fast hashes are wrong, measure the per-hash cost of scrypt, PBKDF2, bcrypt and Argon2id on your machine, find the knee of a login endpoint, and show that a correct hash can still be turned into a denial-of-service weapon.

### Setup

Tools: Python 3 (for `hashlib`), `docker` (the `argon2` command line in a throwaway Debian container, and `pgcrypto` in the Postgres container for bcrypt).

### Tasks

1. **The fast hash.** Time one million SHA-256 digests on one core:
   ```sh
   python3 - <<'EOF'
   import hashlib, time
   t = time.perf_counter()
   for _ in range(1_000_000): hashlib.sha256(b"password").digest()
   dt = time.perf_counter() - t; print(f"{1e6/dt:,.0f} hashes/s on one core (Python)")
   EOF
   ```
   Estimate how long a 10^9-word dictionary takes on one core, and on a GPU at 10^10 hashes/s (README section 4.1).
2. **KDF cost table.** Measure the time per hash:
   ```sh
   python3 - <<'EOF'
   import hashlib, time
   for lg in (14, 15, 16, 17):
       n = 2**lg; t = time.perf_counter()
       hashlib.scrypt(b"pw", salt=b"s"*16, n=n, r=8, p=1, maxmem=512*2**20)
       print(f"scrypt N=2^{lg} memory={128*n*8//2**20} MiB  {(time.perf_counter()-t)*1000:.1f} ms")
   for it in (100_000, 600_000):
       t = time.perf_counter(); hashlib.pbkdf2_hmac("sha256", b"pw", b"s"*16, it)
       print(f"pbkdf2-sha256 {it} iterations  {(time.perf_counter()-t)*1000:.1f} ms")
   EOF
   docker run --rm debian:bookworm-slim sh -c 'apt-get update -qq >/dev/null && apt-get install -y -qq argon2 >/dev/null 2>&1 && for k in 19456 47104 65536; do echo "m=$k KiB:"; echo -n pw | argon2 somesaltsomesalt -id -t 2 -k $k -p 1 | grep seconds; done'
   pg -c '\timing on' -c "CREATE EXTENSION IF NOT EXISTS pgcrypto" -c "SELECT crypt('pw', gen_salt('bf', 10)) IS NOT NULL AS bf10" -c "SELECT crypt('pw', gen_salt('bf', 12)) IS NOT NULL AS bf12" | grep -E 'Time|bf'
   ```
3. **Capacity formula.** With `c` cores and a hash of `t` seconds, the ceiling is about `c / t` logins per second. Predict it for your machine (`sysctl -n hw.ncpu` or `nproc`) with scrypt N=2^14, then also compute the memory held at 64 concurrent logins (`64 x 16 MiB`).
4. **Find the knee.** `start "" 16384`; create a body file with alice's correct password, then ramp:
   ```sh
   echo '{"tenant":"acme","user":"alice","password":"correct-horse-1"}' > $W/login.json
   sdm load http --url $A/login --method POST --body-file $W/login.json --header "Content-Type: application/json" \
     --rps-profile "0s:50,30s:500" --duration 30s --interval 5s --timeout 3s --concurrency 1024
   ```
   Note the interval where p50 leaves the baseline and errors begin. Compare with your prediction.
5. **Weaponize it.** Restart with a heavier hash and uniform errors: `start "enum" 65536` (about 150 ms per hash). An attacker sends 100 logins/s for **nonexistent** users (`{"tenant":"acme","user":"nosuchuser","password":"x"}`) while a legitimate client reads `GET /invoices` at 10 req/s. Record the legitimate client's success rate and latency:
   ```sh
   echo '{"tenant":"acme","user":"nosuchuser","password":"x"}' > $W/bad.json
   TQ=$(tok acme alice correct-horse-1)
   sdm load http --url $A/invoices --header "Authorization: Bearer $TQ" --rps 10 --duration 15s --timeout 5s --report text > $W/legit.txt &
   sdm load http --url $A/login --method POST --body-file $W/bad.json --rps 100 --duration 15s --timeout 5s --concurrency 512 --report text > $W/attack.txt
   wait; sed -n 2,5p $W/legit.txt
   ```
   Repeat with `start "enum,rate" 65536` (limiter in front of hashing).

### What to measure

Hashes per second; ms and MiB per KDF configuration; the login knee in req/s; the legitimate client's success rate and p50 during the attack, with and without the limiter.

### Expected observations (hardware-dependent)

* SHA-256: millions of hashes per second per core even in Python (about 3 million per second on a laptop: 0.33 s per million); native and GPU code is 10-1000x faster. A 10^9-word dictionary falls in about 5-6 minutes on one such core and in a fraction of a second at 10^10 per second: unsalted fast hashes are not protection.
* scrypt N=2^14 (16 MiB) about 35 ms, 2^15 about 70 ms, 2^16 about 150 ms, 2^17 (128 MiB) about 300 ms: time and memory double together. PBKDF2 with 600,000 iterations about 70 ms and no memory hardness. bcrypt cost 10 about 60 ms, cost 12 about 240 ms (4x per +2). Argon2id m=19 MiB, t=2 about 25-30 ms, m=64 MiB about 100 ms.
* Capacity: for scrypt N=2^14 on 10 cores the arithmetic ceiling is `10 / 0.035` = about 290 logins/s; the measured knee of the Python reference is lower, **about 150-250/s** (interpreter, thread and socket overhead), after which latency climbs to seconds and requests time out or reset. Your knee should be within 2x of `cores / t_hash`.
* The weapon: with a 150 ms hash on 10 cores the ceiling is about 65 hashes/s, so 100/s of unknown-user logins saturates the box. The legitimate `GET /invoices` client sees most requests slow or failing (in the reference run only 24 of 151 succeeded, p50 about 650 ms, p99 about 4.6 s) **although the attacker never guessed a password**. With `enum,rate` the attacker's requests are refused with 429 after the per-IP budget, before hashing, and the legitimate client is back to single-digit milliseconds.

### Break it

With the open version (`start "" 16384`) the unknown-user path costs 0.7 ms, so the *same* flood is harmless but the *enumeration oracle* leaks. Show the trade: `enum` closes the oracle and opens the DoS; the limiter before the hash closes the DoS. Then try the per-account limiter alone against an attacker who sends each request with a *different* username: why does it not help, and which limiter dimension does?

### Reflection

1. Why is a 100 ms hash a feature for the defender and a bug for the capacity planner? 2. What is the pepper protecting against that a salt is not? 3. Your hash costs 150 ms and you must serve 500 logins/s at peak: how many cores and how much RAM, and what architectural options (a separate login service, bounded worker pool, queue limit) keep other endpoints alive? 4. Why must unknown users still be hashed?

### Cleanup

`start ""`.

---

## Lab 4: Per-tenant limits and noisy-neighbor isolation

### Goal

Show a noisy tenant degrading a quiet one through a shared pool, then add per-tenant rate and concurrency limits and prove with `sdm load` that the quiet tenant's latency is protected and the noisy tenant is capped at about `burst + rate x time`.

### Setup

The `/export` endpoint models a shared resource (8 workers, 50 ms each, about 160 req/s of capacity). Start `start ""` for the open version and `start "tenantlimit"` for the fixed one.

```sh
run() {
  TQ=$(tok acme alice correct-horse-1); TN=$(tok globex mallory hunter2-hunter2)
  sdm load http --url $A/export --header "Authorization: Bearer $TQ" --rps 20 --duration 20s --timeout 5s --report text > $W/quiet.txt &
  if [ "$1" != alone ]; then
    sdm load http --url $A/export --header "Authorization: Bearer $TN" --rps 400 --duration 20s --timeout 5s --concurrency 1024 --report text > $W/noisy.txt
  fi
  wait; echo quiet:; sed -n 2,5p $W/quiet.txt; [ "$1" != alone ] && { echo noisy:; sed -n 2,5p $W/noisy.txt; }
}
```

### Tasks

1. Baseline: `start ""; run alone` (quiet tenant alone at 20 req/s).
2. Noisy neighbor, no limits: `run noisy`. Record the quiet tenant's success rate, p50 and p99.
3. Compute the expected quiet-tenant wait from the arithmetic: capacity `8/0.05 = 160` req/s, offered load 420 req/s, queue wait bound 3 s.
4. Fixed: `start "tenantlimit"; run noisy`. Record the quiet tenant's numbers and how many of the noisy tenant's requests were admitted (200) versus rejected (429).
5. Verify the admission formula: noisy admitted is at most `burst + rate x t = 40 + 20 x 20 = 440`.
6. Read the limiter code (`allow()` and the `tenantlimit` branch) and say what the concurrency cap protects that the rate limit alone does not. Then port a token bucket per tenant to your language (README 12.3 has the integer-millitoken form) and test it with a fake clock.

### What to measure

Quiet tenant: success ratio, p50 and p99; noisy tenant: admitted, 429s, 503s; time-to-recover after the noisy load stops.

### Expected observations (hardware-dependent; the shape is not)

* Alone: all 400 succeed, p50 about 60 ms (50 ms of work plus overhead), p99 about 150 ms.
* Noisy, no limits (reference run): the quiet tenant gets only **170 of 400 successes**, **230 are 503** (pool wait timeouts after 3 s), and the successful ones have p50 about **3 s**. The noisy tenant itself gets about 3,100 of 7,000 sent through. The quiet customer experiences an outage caused by someone else.
* With `tenantlimit`: the quiet tenant is back to **400 of 400** successes with p99 about 165 ms (within about 1.1x of alone), and the noisy tenant is capped: **about 405-440 admitted** of 8,000, the rest 429 in about 1.4 ms median. Note that bursts or a too-low concurrency cap can clip the *quiet* tenant too: an earlier version of this lab used a cap of 3 and 5% of the quiet tenant's requests got 429, which is a lesson in sizing `c` above the legitimate tenant's peak concurrency (`20 req/s x 65 ms` is only 1.3 on average, but bursts and GC pauses push it higher).

### Break it

Remove the concurrency cap from the fixed variant (set `INFLIGHT` limit very high, or delete that branch) and keep only the token bucket. Have the noisy tenant send 20 req/s of *slow* requests (add `?ms=` or use a heavier endpoint) so the rate is compliant but each request holds a worker for seconds. Observe the quiet tenant degrade although the noisy tenant never exceeds its rate limit. This is why concurrency limits and cost-aware limits exist.

### Reflection

1. Which resource is the real bottleneck in your own system's noisy-neighbor story, and where would the limiter go? 2. Why return `Retry-After` and what does a client that ignores it do to a retry storm (module 07)? 3. How would you charge an export 100 tokens and a read 1? 4. How do you keep the per-tenant bucket map from becoming a memory-exhaustion vulnerability keyed by attacker-chosen strings?

### Cleanup

`pkill -f vuln_api.py`.

---

## Lab 5: Row-level security, and the pooler leak

### Goal

Enforce tenant isolation inside Postgres with RLS, verify it fails closed, measure its cost, then reproduce the cross-tenant leak that a session-level `SET` causes under PgBouncer transaction pooling and fix it with `SET LOCAL`.

### Setup

```sh
pg <<'EOF'
CREATE EXTENSION IF NOT EXISTS pgcrypto;
CREATE ROLE app_rw LOGIN PASSWORD 'rw' NOSUPERUSER NOBYPASSRLS;
CREATE TABLE tenants (id uuid PRIMARY KEY, slug text UNIQUE NOT NULL);
INSERT INTO tenants VALUES ('11111111-1111-1111-1111-111111111111','acme'),('22222222-2222-2222-2222-222222222222','globex');
CREATE TABLE invoices (
  id bigserial PRIMARY KEY, tenant_id uuid NOT NULL REFERENCES tenants(id),
  amount_cents bigint NOT NULL, created_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ON invoices (tenant_id, created_at);
INSERT INTO invoices (tenant_id, amount_cents, created_at)
SELECT CASE WHEN g % 2 = 0 THEN '11111111-1111-1111-1111-111111111111'::uuid ELSE '22222222-2222-2222-2222-222222222222'::uuid END,
       (g * 37) % 100000, now() - (g || ' seconds')::interval
FROM generate_series(1, 200000) g;
GRANT SELECT, INSERT, UPDATE, DELETE ON invoices TO app_rw;
GRANT USAGE ON SEQUENCE invoices_id_seq TO app_rw;
GRANT SELECT ON tenants TO app_rw;
ANALYZE invoices;
EOF
```

A helper that connects as the unprivileged role (host `127.0.0.1` forces password auth):

```sh
rw() { docker compose -f infra/compose/postgres.yml exec -T -e PGPASSWORD=rw postgres psql -h 127.0.0.1 -U app_rw -d app "$@"; }
```

### Tasks

1. Before enabling RLS, run `SELECT count(*) FROM invoices` as `app_rw`: all 200,000 rows. This is the "forgotten WHERE" bug.
2. Enable RLS exactly as README 5.4, with `FORCE`, but use the robust predicate that treats an empty setting as NULL:
   ```sql
   ALTER TABLE invoices ENABLE ROW LEVEL SECURITY;
   ALTER TABLE invoices FORCE ROW LEVEL SECURITY;
   CREATE POLICY tenant_isolation ON invoices
     USING      (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
     WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);
   ```
3. As `app_rw`: (a) count with no tenant set; (b) in a transaction `SET LOCAL app.tenant_id = '<acme id>'` and count; (c) try to read globex rows by explicit `WHERE tenant_id = <globex>`; (d) try `UPDATE` of globex rows; (e) try to `INSERT` a row for globex; (f) after the transaction ends, count again. Also run the count as the `app` **superuser** and explain.
4. Prove that the unmodified README predicate (without `NULLIF`) misbehaves after a `SET LOCAL` has been used once on a connection (the setting reverts to the empty string, not NULL). Try it on a fresh policy and record the error.
5. Measure the cost: `EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF) SELECT sum(amount_cents) FROM invoices WHERE created_at > now() - interval '1 hour'` inside `BEGIN; SET LOCAL app.tenant_id = ...;` as `app_rw`, then the same query as the superuser with an explicit `WHERE tenant_id = ...`. Compare plans and times. Then replace the policy with one that uses a subquery (`tenant_id IN (SELECT id FROM tenants WHERE slug = current_setting('app.slug', true))`) and compare again.
6. **The pooler leak.** Run PgBouncer in transaction mode with a pool of one server connection in front of the same database (so two clients share a backend):
   ```sh
   docker build -q -t sdm-pgbouncer infra/pgbouncer
   docker run -d --name m13pgb --network sdm-postgres_default -e DB_HOST=postgres -e DB_NAME=app -e DB_USER=app -e DB_PASSWORD=app \
     -e POOL_MODE=transaction -e DEFAULT_POOL_SIZE=1 -p 6432:6432 sdm-pgbouncer
   B() { docker compose -f infra/compose/postgres.yml exec -T -e PGPASSWORD=app postgres psql -h m13pgb -p 6432 -U app -d app "$@"; }
   ```
   (`app` is a superuser, which bypasses RLS, so the demonstration uses `SET ROLE` to become `app_rw`, exactly the sort of session state an application sets.)
   * Client A (leaky): `B -c "SET ROLE app_rw; SET app.tenant_id='11111111-1111-1111-1111-111111111111';"`
   * Client B (a different connection that never authenticated as acme): `B -c "SELECT current_user, current_setting('app.tenant_id', true) AS tenant, count(*) AS rows_visible FROM invoices;"`
   * Reset: `B -c "RESET ROLE; RESET app.tenant_id;"`
   * Correct form: `B -c "BEGIN; SET LOCAL ROLE app_rw; SET LOCAL app.tenant_id='1111...'; SELECT count(*) FROM invoices; COMMIT;"` and then the same client-B query.
7. Write the **isolation test** you would put in CI: for each table with a `tenant_id`, as `app_rw` with tenant A set, assert zero rows from tenant B and a failing cross-tenant insert; and an assertion that no application role is a superuser or has `BYPASSRLS` (`SELECT rolname FROM pg_roles WHERE rolsuper OR rolbypassrls`).

### What to measure

Row counts in each step; the error text of each rejected write; plan shape and execution time with RLS versus an explicit filter; rows visible to client B in the leak.

### Expected observations

* Task 1: 200,000. Task 3: (a) **0** (fails closed); (b) **100,000**; (c) **0**; (d) `UPDATE 0`; (e) `ERROR: new row violates row-level security policy for table "invoices"`; (f) the setting is gone and the count is 0 again. The superuser sees **200,000**: superusers and `BYPASSRLS` roles skip policies, which is why the application must not connect as one.
* Task 4: with the plain `current_setting('app.tenant_id', true)::uuid` predicate, the first statement on a connection that never set the variable gives 0 rows, but after any `SET LOCAL` has run on that connection the variable reverts to `''` and the cast fails with `ERROR: invalid input syntax for type uuid: ""`. Still closed, but as an outage that appears only on reused connections; `NULLIF(..., '')` makes it a clean empty set. (This differs from the README's statement that the setting is NULL when unset; it holds only until the setting has been used once in that session. Verify on your Postgres version.)
* Task 5: with an equality policy the plan uses the `(tenant_id, created_at)` index (Bitmap Index Scan with the policy predicate in `Index Cond`), about 1,800 rows, execution well under 1 ms; the overhead against an explicit filter is within noise. The subquery variant may still plan acceptably on this tiny data; compare at scale and note any change of plan. Policies using functions that are not `LEAKPROOF` can prevent index use; measure rather than assume.
* Task 6: client B returns **`current_user = app_rw`, tenant `1111...`, `rows_visible = 100000`**: a connection that never authenticated as acme sees acme's rows (and runs as the wrong role). After the `SET LOCAL` form, client B shows `current_user = app` and an empty tenant: nothing leaks. This bug is invisible to any single-connection test.

### Break it

Create a table `notes` with a `tenant_id` and **forget** `ENABLE ROW LEVEL SECURITY`; run your CI check from task 7 and confirm it catches it (query `pg_class.relrowsecurity` for every table having a `tenant_id` column). Then grant `app_rw` `BYPASSRLS` (`ALTER ROLE app_rw BYPASSRLS`) and confirm the role-attribute assertion fails. Revert.

### Reflection

1. Why is RLS a backstop and not the only control? 2. What failure does `FORCE ROW LEVEL SECURITY` prevent? 3. A background job connects directly and not through the API: how does it get its tenant context, and what does it do on failure to set it? 4. What would you do with a table that holds both tenant-owned and global reference rows?

### Cleanup

```sh
docker rm -f m13pgb
pg -c "DROP TABLE IF EXISTS invoices, tenants CASCADE" -c "DROP ROLE IF EXISTS app_rw"
```

---

## Lab 6: Envelope encryption, rotation and crypto-shredding

### Goal

Build envelope encryption with a separate "KMS" boundary (a schema only reachable through audited functions), per-tenant KEKs, per-object DEKs, an encryption context that defeats the confused deputy, KEK rotation with re-wrap, and crypto-shredding that makes backups unreadable. It is built from PostgreSQL's `pgcrypto` (OpenPGP symmetric encryption with an integrity check) so you need no external service; the structure is exactly the one in README 8.3.

### Setup

Save the following as `$W/kms.sql` and run `pg < $W/kms.sql`.

<details><summary>kms.sql</summary>

```sql
CREATE EXTENSION IF NOT EXISTS pgcrypto;
DROP SCHEMA IF EXISTS kms CASCADE;
CREATE SCHEMA kms;
CREATE TABLE kms.keks (kek_id text NOT NULL, version int NOT NULL, material bytea, status text NOT NULL DEFAULT 'active', PRIMARY KEY (kek_id, version));
CREATE TABLE kms.audit (id bigserial PRIMARY KEY, at timestamptz NOT NULL DEFAULT now(), caller name NOT NULL DEFAULT session_user,
                        op text NOT NULL, kek_id text, version int, ok boolean NOT NULL);

CREATE FUNCTION kms.create_kek(p_kek text) RETURNS void LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_catalog, pg_temp AS
$$ INSERT INTO kms.keks (kek_id, version, material) VALUES (p_kek, 1, gen_random_bytes(32)); $$;

CREATE FUNCTION kms.rotate(p_kek text) RETURNS int LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_catalog, pg_temp AS
$$ INSERT INTO kms.keks SELECT p_kek, max(version) + 1, gen_random_bytes(32) FROM kms.keks WHERE kek_id = p_kek AND status = 'active'
   HAVING count(*) > 0 RETURNING version; $$;

CREATE FUNCTION kms.generate_data_key(p_kek text, p_ctx text, OUT dek bytea, OUT wrapped bytea, OUT kek_version int)
LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_catalog, pg_temp AS $$
DECLARE m bytea;
BEGIN
  SELECT k.version, k.material INTO kek_version, m FROM kms.keks k WHERE k.kek_id = p_kek AND k.status = 'active' ORDER BY k.version DESC LIMIT 1;
  IF NOT FOUND THEN RAISE EXCEPTION 'no active key %', p_kek; END IF;
  dek := gen_random_bytes(32);
  wrapped := pgp_sym_encrypt_bytea(convert_to(p_ctx, 'UTF8') || '\x00'::bytea || dek, encode(m, 'hex'), 'cipher-algo=aes256');
  INSERT INTO kms.audit (op, kek_id, version, ok) VALUES ('generate', p_kek, kek_version, true);
END $$;

-- Returns NULL (and logs the failure) instead of raising: an exception would roll back the audit row.
CREATE FUNCTION kms.unwrap(p_kek text, p_version int, p_wrapped bytea, p_ctx text) RETURNS bytea
LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_catalog, pg_temp AS $$
DECLARE m bytea; plain bytea; pos int; result bytea;
BEGIN
  SELECT k.material INTO m FROM kms.keks k WHERE k.kek_id = p_kek AND k.version = p_version AND k.status <> 'destroyed';
  IF m IS NOT NULL THEN
    BEGIN
      plain := pgp_sym_decrypt_bytea(p_wrapped, encode(m, 'hex'));
      pos := position('\x00'::bytea in plain);
      IF pos > 0 AND substring(plain from 1 for pos - 1) = convert_to(p_ctx, 'UTF8') THEN result := substring(plain from pos + 1); END IF;
    EXCEPTION WHEN OTHERS THEN result := NULL;
    END;
  END IF;
  INSERT INTO kms.audit (op, kek_id, version, ok) VALUES ('unwrap', p_kek, p_version, result IS NOT NULL);
  RETURN result;
END $$;

CREATE FUNCTION kms.rewrap(p_kek text, p_version int, p_wrapped bytea, p_ctx text, OUT wrapped bytea, OUT kek_version int)
LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_catalog, pg_temp AS $$
DECLARE d bytea; m bytea;
BEGIN
  d := kms.unwrap(p_kek, p_version, p_wrapped, p_ctx);
  IF d IS NULL THEN RAISE EXCEPTION 'cannot unwrap'; END IF;
  SELECT k.version, k.material INTO kek_version, m FROM kms.keks k WHERE k.kek_id = p_kek AND k.status = 'active' ORDER BY k.version DESC LIMIT 1;
  wrapped := pgp_sym_encrypt_bytea(convert_to(p_ctx, 'UTF8') || '\x00'::bytea || d, encode(m, 'hex'), 'cipher-algo=aes256');
  INSERT INTO kms.audit (op, kek_id, version, ok) VALUES ('rewrap', p_kek, kek_version, true);
END $$;

CREATE FUNCTION kms.destroy(p_kek text) RETURNS int LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_catalog, pg_temp AS
$$ WITH u AS (UPDATE kms.keks SET material = NULL, status = 'destroyed' WHERE kek_id = p_kek RETURNING 1) SELECT count(*)::int FROM u; $$;

REVOKE ALL ON SCHEMA kms FROM PUBLIC; REVOKE ALL ON ALL TABLES IN SCHEMA kms FROM PUBLIC; REVOKE ALL ON ALL FUNCTIONS IN SCHEMA kms FROM PUBLIC;
CREATE ROLE app_kms LOGIN PASSWORD 'kms';
GRANT USAGE ON SCHEMA kms TO app_kms;
GRANT EXECUTE ON FUNCTION kms.generate_data_key(text,text), kms.unwrap(text,int,bytea,text), kms.rewrap(text,int,bytea,text) TO app_kms;
CREATE TABLE vault (tenant text NOT NULL, id bigserial, ciphertext bytea NOT NULL, wrapped_dek bytea NOT NULL, kek_version int NOT NULL, PRIMARY KEY (tenant, id));
GRANT SELECT, INSERT, UPDATE ON vault TO app_kms; GRANT USAGE ON SEQUENCE vault_id_seq TO app_kms;
SELECT kms.create_kek('tenant/acme'), kms.create_kek('tenant/globex');
```

</details>

The application role `app_kms` can call the KMS functions and use the `vault` table but cannot read `kms.keks`. (In production the KMS is a separate service or HSM; the schema boundary models "key material never reaches the app".)

```sh
kmsq() { docker compose -f infra/compose/postgres.yml exec -T -e PGPASSWORD=kms postgres psql -h 127.0.0.1 -U app_kms -d app "$@"; }
```

### Tasks

1. **Seal.** As `app_kms`: generate a data key under context `tenant=acme`, encrypt a secret locally with the DEK, store the ciphertext and the *wrapped* DEK:
   ```sql
   WITH k AS (SELECT * FROM kms.generate_data_key('tenant/acme', 'tenant=acme'))
   INSERT INTO vault (tenant, ciphertext, wrapped_dek, kek_version)
   SELECT 'acme', pgp_sym_encrypt('ssn=123-45-6789', encode(dek, 'hex')), wrapped, kek_version FROM k;
   ```
2. **Open.** Decrypt it by unwrapping the DEK with the right context. Then try the **confused deputy**: unwrap acme's row with context `tenant=globex`.
3. **Blast radius.** As `app_kms`, run `SELECT * FROM kms.keks` and `SELECT * FROM kms.audit`. As the `app` superuser, show the audit entries (including the failed unwrap).
4. **Rotate.** `SELECT kms.rotate('tenant/acme')`; confirm old rows still open (they carry `kek_version = 1`), new rows get version 2.
5. **Re-wrap** every v1 row to the newest KEK **without touching `ciphertext`**:
   ```sql
   UPDATE vault v SET (wrapped_dek, kek_version) =
     (SELECT r.wrapped, r.kek_version FROM kms.rewrap('tenant/acme', v.kek_version, v.wrapped_dek, 'tenant=acme') r)
   WHERE kek_version = 1;
   ```
6. **Crypto-shred.** Take a backup of `vault` first (`docker compose -f infra/compose/postgres.yml exec -T postgres pg_dump -U app -d app -t vault > $W/vault-backup.sql`), then `SELECT kms.destroy('tenant/acme')`, then try to open every acme row, **including the rows from the backup restored into a scratch database**. Key material lives only in `kms.keks` (not in the dump), which is the point.
7. **Cache budget.** At 5,000 reads/s per node and a DEK cache TTL of 60 s with 2,000 distinct active tenants, estimate KMS unwrap calls per second with and without the cache (README 8.3: 5-20 ms per KMS call).

### What to measure

Success/failure of each unwrap; `kms.audit` counts by operation and outcome; that `ciphertext` is byte-identical before and after re-wrap (`md5(ciphertext)`); the time to re-wrap N rows; the KMS call rate.

### Expected observations

* Task 2: the right context returns `ssn=123-45-6789`; the globex context yields `NULL` (refused) and an audit row with `ok = false`.
* Task 3: `app_kms` gets `permission denied for table keks` (and for `audit`): a compromised application can *ask* for decryptions (and every one is logged) but cannot exfiltrate key material to use offline.
* Tasks 4-5: after rotation the old row (`kek_version 1`) still opens and the new row is version 2; re-wrap moves old rows to version 2 with the `ciphertext` hash unchanged. Re-wrapping a million rows touches only small wrapped keys (tens to a hundred bytes each), not the data.
* Task 6: after `destroy`, **every** acme row, in the live table and in the restored backup, returns NULL; globex rows still open. The audit shows the failed unwraps, which is also your detection signal for someone trying a stale backup.
* Task 7: without a cache, 5,000 unwraps per second per node, over most KMS quotas and 25-100 s of KMS latency per second of traffic; with the 60 s cache the worst case is `2,000 tenants / 60 s` = about **33 unwraps/s** per node (and fewer if tenants are skewed). The price is a 60 s window in which a revoked grant still decrypts from memory.

### Break it

**Nonce and context mistakes.** (a) Re-run the confused-deputy test but have the application supply the context from the request (`tenant=` + a client-provided header) instead of from the authenticated principal: show that the encryption context only protects you if it comes from a trusted source. (b) Copy acme's `wrapped_dek` onto a globex row and try to open it as globex: it fails; copy acme's whole row as globex data: it *also* fails, because the context is bound. (c) Reuse the same DEK for two objects and explain what you lose (per-object blast radius) even though OpenPGP does not expose the GCM nonce-reuse failure the README warns about.

### Reflection

1. Which operations must be audited and which alert would you build on `kms.audit`? 2. What does destroying the KEK *not* protect (plaintext copies in caches, logs, search indexes)? 3. How long should the KEK deletion waiting period be, and why do real KMS products insist on one? 4. Where would you store the algorithm id and key version so you can migrate ciphers later?

### Cleanup

`pg -c "DROP TABLE IF EXISTS vault" -c "DROP SCHEMA IF EXISTS kms CASCADE" -c "DROP ROLE IF EXISTS app_kms"`

---

## Lab 7: GDPR erasure across logs and backups

### Goal

Design and test erasure for data that lives in an immutable log and in backups: keep PII out of the log by tokenizing, crypto-shred the residue with per-subject keys, record an **erasure ledger**, and prove that restoring an old backup and replaying the ledger makes the erased subject disappear again.

### Setup

```sh
pg <<'EOF'
CREATE EXTENSION IF NOT EXISTS pgcrypto;
DROP SCHEMA IF EXISTS gdpr CASCADE; CREATE SCHEMA gdpr; SET search_path = gdpr, public;
CREATE TABLE person (subject_id uuid PRIMARY KEY, email text NOT NULL, username text NOT NULL);       -- mutable PII store
CREATE TABLE subject_keys (subject_id uuid PRIMARY KEY, dek bytea NOT NULL);                          -- per-subject key (wrapped in real life)
CREATE TABLE events (id bigserial PRIMARY KEY, subject_id uuid NOT NULL, ts timestamptz NOT NULL,
                     event_type text NOT NULL, payload_enc bytea NOT NULL);                            -- stands in for the immutable log
CREATE TABLE erasure_ledger (subject_hash bytea PRIMARY KEY, erased_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE ledger_salt (salt bytea NOT NULL);
INSERT INTO ledger_salt VALUES (gen_random_bytes(16));
INSERT INTO person SELECT gen_random_uuid(), 'user' || g || '@example.test', 'user' || g FROM generate_series(1, 1000) g;
INSERT INTO subject_keys SELECT subject_id, gen_random_bytes(32) FROM person;
INSERT INTO events (subject_id, ts, event_type, payload_enc)
SELECT p.subject_id, now() - (g || ' minutes')::interval, 'view',
       pgp_sym_encrypt(jsonb_build_object('email', p.email, 'ip', '203.0.113.' || (g % 250))::text, encode(k.dek, 'hex'))
FROM person p JOIN subject_keys k USING (subject_id), generate_series(1, 20) g;
CREATE FUNCTION ledger_hash(s uuid) RETURNS bytea LANGUAGE sql STABLE AS $$ SELECT digest((SELECT salt FROM ledger_salt) || s::text::bytea, 'sha256') $$;
CREATE FUNCTION erase_subject(s uuid) RETURNS void LANGUAGE sql AS $$
  INSERT INTO erasure_ledger(subject_hash) VALUES (ledger_hash(s)) ON CONFLICT DO NOTHING;
  DELETE FROM person WHERE subject_id = s;
  DELETE FROM subject_keys WHERE subject_id = s; $$;
CREATE FUNCTION replay_ledger() RETURNS int LANGUAGE sql AS $$
  WITH d1 AS (DELETE FROM person p USING erasure_ledger l WHERE ledger_hash(p.subject_id) = l.subject_hash RETURNING 1),
       d2 AS (DELETE FROM subject_keys k USING erasure_ledger l WHERE ledger_hash(k.subject_id) = l.subject_hash RETURNING 1)
  SELECT (SELECT count(*) FROM d1)::int + (SELECT count(*) FROM d2)::int $$;
SELECT count(*) AS events FROM events;
EOF
```

(The `events` table is append-only by policy; the table stands in for a Kafka topic or WORM store. The mutable `person` table holds the identity; events reference only the opaque `subject_id`.)

### Tasks

1. **Data map.** List every place a person's data could live in a real version of this system (primary DB, search index, cache, object store, queues and dead-letter queues, warehouse, logs, backups, third-party processors) and mark which your design covers.
2. **Back up first.** `docker compose -f infra/compose/postgres.yml exec -T postgres pg_dump -U app -d app -n gdpr -Fc -f /tmp/before.dump`.
3. **Erase one subject.** Pick a subject, show one decrypted event payload, then `SELECT gdpr.erase_subject('<id>')`. Show: person row gone, key gone, **the events are still in the log** and are now undecryptable. Try to decrypt an event of the erased subject.
4. **The backup resurrects them.** Restore `before.dump` into a scratch database (`CREATE DATABASE app_restore`; `CREATE EXTENSION pgcrypto` there; `pg_restore -d app_restore`). Count persons.
5. **Replay the ledger** into the restored database (copy `erasure_ledger` and `ledger_salt` from the live database; the ledger lives outside the backup in a real design) and run `replay_ledger()`. Count persons again.
6. Write the **restore runbook**: the steps in order, who may restore, and the check that must pass before the restored database serves traffic (count of ledger hashes matching live rows equals zero).
7. Pseudonymization versus anonymization: events carry `ip`. Decide whether the payload after shredding is still personal data, and whether `subject_id` itself is.

### What to measure

Rows per table before and after; decryptability of the erased subject's events; time of `erase_subject` (it is O(subject's rows in mutable stores), not O(log size)); persons after restore and after replay.

### Expected observations

* Task 3: `person` 999 rows; the erased subject's 20 events remain in `events`, but decrypting them is impossible once the key row is deleted (the key is the only copy). `erase_subject` is a few milliseconds regardless of log size.
* Task 4: persons after restore: **1000**. The erased subject is back, which is the failure mode this lab exists to demonstrate.
* Task 5: `replay_ledger()` returns **2** (one `person` row, one key row) and persons becomes **999**.
* The ledger stores only a *salted hash* of the subject id, so it is not itself a list of erased people; without the salt it cannot be used to confirm membership. If you used an unsalted hash of a low-entropy identifier (an email, a phone number) the ledger would be dictionary-attackable.

### Break it

(a) Take the backup, erase the subject, restore, and **forget** to replay: show the resurrected subject. Write the restore check that makes this impossible to forget (a verification query run by the restore script that fails if any live subject's ledger hash is in the ledger). (b) Add a derived copy: a `search_index` table with the subject's email in plaintext, populated by a trigger. After erasure, the email is still there. Extend `erase_subject` (or an outbox consumer) to cover it, and add a test that scans *every* table's text columns for the erased email, which is your data-map regression test. (c) Tokenize instead: remove `email` from the event payload and show that the shredding step becomes unnecessary for that field.

### Reflection

1. Per-subject DEKs: how do you store a million of them without a million KMS keys? 2. What deadline applies to a DSAR and how does your automation prove it met it? 3. Which of the options in README 11.3 would you pick for a Kafka topic and why? 4. What does "bounded backup retention" need to say in the privacy policy and in the runbook?

### Cleanup

```sh
docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d postgres -c "DROP DATABASE IF EXISTS app_restore"
pg -c "DROP SCHEMA IF EXISTS gdpr CASCADE"
```

---

## Lab 8: DDoS tabletop and load-balancer mitigation

### Goal

Flood a small origin behind HAProxy with an abusive client while a legitimate client uses it, measure the damage, then add a per-client request-rate and connection limit at the load balancer and measure again. Also run a paper tabletop for the layers HAProxy cannot help with.

### Setup

The origin is an `sdm backend` with a deliberately small capacity; HAProxy runs in a container and reaches it through the host.

```sh
sdm backend --port 9201 --name origin > $W/origin.log 2>&1 &
curl -s -XPOST 127.0.0.1:9201/__admin/config -d '{"latency_ms":{"dist":"const","mean":20},"max_concurrent":8,"queue_len":64}'

cat > $W/hap_open.cfg <<'EOF'
global
    maxconn 4096
defaults
    mode http
    timeout connect 2s
    timeout client 10s
    timeout server 10s
frontend fe
    bind :8085
    default_backend be
backend be
    server s1 host.docker.internal:9201 maxconn 32
EOF
cat > $W/hap_limited.cfg <<'EOF'
global
    maxconn 4096
defaults
    mode http
    timeout connect 2s
    timeout client 10s
    timeout server 10s
frontend fe
    bind :8085
    stick-table type string len 32 size 100k expire 30s store http_req_rate(10s),conn_cur
    http-request track-sc0 req.hdr(X-Client-Id)
    http-request deny deny_status 429 if { sc_http_req_rate(0) gt 1000 }
    http-request deny deny_status 429 if { sc_conn_cur(0) gt 50 }
    default_backend be
backend be
    server s1 host.docker.internal:9201 maxconn 32
EOF

hap() { docker rm -f m13hap >/dev/null 2>&1; docker run -d --name m13hap -p 8085:8085 -v $W/hap_$1.cfg:/usr/local/etc/haproxy/haproxy.cfg:ro haproxy:2.9 >/dev/null; sleep 2; }
attack() {
  sdm load http --url http://127.0.0.1:8085/ --header "X-Client-Id: legit" --rps 30 --duration 15s --timeout 3s --report text > $W/legit.txt &
  sdm load http --url http://127.0.0.1:8085/ --header "X-Client-Id: bot" --rps 1500 --duration 15s --timeout 3s --concurrency 2048 --report text > $W/bot.txt
  wait; echo legit:; sed -n 2,5p $W/legit.txt; echo bot:; sed -n 2,3p $W/bot.txt
}
```

The limiter keys on a request header rather than the source address because both clients come from the same host (the README's caveat: a per-source limit would throttle your own test traffic too). In production you key on the address your own edge appended and, behind a CDN, on the real client address it forwards; never on a header the client controls.

### Tasks

1. Capacity arithmetic first: origin capacity `8 / 0.02 s` = 400 req/s. The bot offers 1,500 req/s. Predict the legitimate client's experience.
2. `hap open; attack`. Record the legitimate client's success ratio, p50 and p99.
3. `hap limited; attack`. Record the same, and how many bot requests were admitted versus refused.
4. Explain each of the two rules: the rate rule (`http_req_rate(10s) > 1000`, that is 100 req/s) and the connection rule (`conn_cur > 50`).
5. **Tabletop.** For each attack, name the layer, the exhausted resource, where you mitigate, and what you do first: (a) a 300 Gbps UDP reflection flood at your public IP; (b) a SYN flood at 5 million packets/s; (c) 600,000 req/s of HTTP/2 Rapid-Reset-style abuse against the CDN; (d) 10,000 residential-IP bots sending 1 login/s each; (e) a legitimate customer's integration with a retry bug. Add one sentence each on how you would know it is happening (the metric) and who you would call.
6. **Capacity arithmetic for L7.** If a search request costs 5 ms CPU and your origin has 16 cores, capacity is `16 / 0.005 = 3,200 req/s`. A botnet of 10,000 nodes each sending 1 req/s is 10,000 req/s: why do per-IP limits not help, and which two measures from README 9.3 do?

### What to measure

Legitimate client: success ratio, p50, p99; bot: admitted versus 429; origin `GET /__admin/stats` (rejected, queue depth).

### Expected observations (hardware-dependent)

* Open: the legitimate client is crushed: in the reference run **only 198 of 451** requests succeeded (44%), with p50 about 2 s and the rest 503, because 1,500 bot req/s against 400 req/s of capacity fills the bounded queue and the proxy's connection slots; the bot itself is mostly refused as well.
* Limited: the legitimate client succeeded **449 of 451** with p50 about 34 ms and p99 about 300 ms; the bot saw almost every request refused with 429 (22,231 of 22,500 in the reference run) and only a few hundred got through before the connection and rate caps tripped.
* Both are consistent with load shedding earlier is cheaper: a 429 from HAProxy never touches the origin.

### Break it

Change the legitimate client's header to `X-Client-Id: bot` and re-run the limited case: your own customer is now throttled, because the key is a *client-supplied* header. Then move the key to the one thing the client cannot choose (the address, here the Docker gateway) and explain why in this lab that would throttle both clients together. Finally, give the bot `--header "X-Client-Id: bot-N"` with several different values by running several `sdm load` processes: per-key limits do nothing against a botnet that rotates identities; what do you add (global limits, priority classes, cache, challenge)?

### Reflection

1. What does it cost the attacker to rent 1 Tbps versus what it costs you to buy it? 2. Where would you cache so that an anonymous page costs the origin nearly nothing? 3. How do you keep health checks and paid traffic alive while shedding the rest (priority)? 4. How do client retries make this worse and what do `Retry-After` and jittered backoff do?

### Cleanup

```sh
docker rm -f m13hap; pkill -f "sdm backend --port 9201"
```

---

## Lab 9: A tamper-evident audit log

### Goal

Build an append-only audit table whose rows are hash-chained, show that an edit or deletion in the middle is detected, show what a hash chain **cannot** detect (truncating the tail) and fix it with an external anchor, and measure the write cost of serialization.

### Setup

```sh
pg <<'EOF'
CREATE EXTENSION IF NOT EXISTS pgcrypto;
DROP TABLE IF EXISTS audit_event;
CREATE TABLE audit_event (
  seq bigserial PRIMARY KEY, tenant_id text NOT NULL, actor text NOT NULL, action text NOT NULL, resource text NOT NULL,
  outcome text NOT NULL CHECK (outcome IN ('allowed','denied','error')), at timestamptz NOT NULL DEFAULT clock_timestamp(),
  prev_hash bytea NOT NULL, hash bytea NOT NULL);
CREATE FUNCTION audit_canonical(e audit_event) RETURNS bytea LANGUAGE sql IMMUTABLE AS
$$ SELECT convert_to(concat_ws('|', e.seq, e.tenant_id, e.actor, e.action, e.resource, e.outcome, (extract(epoch FROM e.at) * 1000000)::bigint), 'UTF8') $$;
CREATE FUNCTION audit_chain() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE prev bytea;
BEGIN
  PERFORM pg_advisory_xact_lock(424242);                       -- one writer at a time keeps the chain linear
  SELECT hash INTO prev FROM audit_event ORDER BY seq DESC LIMIT 1;
  NEW.prev_hash := COALESCE(prev, '\x00'::bytea);
  NEW.hash := digest(NEW.prev_hash || audit_canonical(NEW), 'sha256');
  RETURN NEW;
END $$;
CREATE TRIGGER audit_chain_ins BEFORE INSERT ON audit_event FOR EACH ROW EXECUTE FUNCTION audit_chain();
CREATE FUNCTION audit_immutable() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'audit_event is append-only'; END $$;
CREATE TRIGGER audit_no_change BEFORE UPDATE OR DELETE ON audit_event FOR EACH ROW EXECUTE FUNCTION audit_immutable();
CREATE TRIGGER audit_no_truncate BEFORE TRUNCATE ON audit_event FOR EACH STATEMENT EXECUTE FUNCTION audit_immutable();
-- first seq whose stored hash does not match its recomputation, or NULL if the chain is intact
CREATE FUNCTION audit_verify() RETURNS bigint LANGUAGE sql STABLE AS $$
  SELECT min(seq) FROM (
    SELECT e.seq, e.hash, e.prev_hash, digest(e.prev_hash || audit_canonical(e), 'sha256') AS recomputed,
           lag(e.hash) OVER (ORDER BY e.seq) AS expected_prev
    FROM audit_event e) s
  WHERE s.hash <> s.recomputed OR s.prev_hash <> COALESCE(s.expected_prev, '\x00'::bytea) $$;
EOF
```

### Tasks

1. Insert 1,000 events (a mix of `allowed` and `denied`, including **denied** attempts) and run `SELECT count(*), audit_verify() FROM audit_event`.
2. As the application, try `UPDATE` and `DELETE`: both must raise.
3. Play the insider with superuser rights: disable the immutability trigger, change row 500's outcome from `denied` to `allowed`, and run `audit_verify()`. Then delete row 700 and verify again. Re-enable the trigger.
4. **Truncate the tail.** Delete the last 100 rows (with the trigger disabled). Run `audit_verify()`. Then add an external **anchor**: before the tampering, write `SELECT encode(hash,'hex') FROM audit_event ORDER BY seq DESC LIMIT 1` plus the row count to a file outside the database host (here `$W/anchor.txt`); show that comparing against the anchor detects the truncation.
5. Measure the write cost: `INSERT INTO audit_event(...)` as a `pgbench -n -f ins.sql -c 1 -T 8` and with `-c 8`; remove the trigger and repeat. Discuss the serialization (`pg_advisory_xact_lock`) and an alternative of one chain per tenant.
6. Specify what each audit record must contain (who including on-behalf-of, what, when, where, outcome) and what it must **not** contain (secrets, full PII payloads: store references and hashes), and how this interacts with tenant deletion (README 11.4).

### What to measure

First bad `seq` after each tamper; the anchor comparison; inserts per second with and without the chain at 1 and 8 clients.

### Expected observations

* Task 3: after editing row 500, `audit_verify()` returns **500**; after deleting row 700 it still returns 500 (the *first* bad row; also, the deleted row breaks the link at 701). A single flipped field anywhere is caught because every later hash depends on every earlier row.
* Task 4: truncating the tail leaves a **valid** chain (`audit_verify()` returns NULL): a hash chain alone proves the history is consistent, not complete. The anchor comparison (last hash and count) detects it. Anchor often (every N seconds) to a different trust domain: an object store with object-lock/retention, a different cloud account, or a transparency log.
* Task 5 (reference laptop, hardware-dependent): about **6,000 inserts/s at 1 client and about 6,600/s at 8 clients**: adding writers adds almost nothing because the lock serializes them; the chain removes concurrency from the audit path. Without the trigger, 8 clients scale up several-fold. A per-tenant chain (lock key = tenant) restores parallelism across tenants.

### Break it

Defeat your own scheme: as the insider, **recompute** the chain after editing row 500 (update every later row's hash with the same function while the triggers are off). `audit_verify()` now returns NULL. Explain why the chain alone does not stop an attacker who can write the table and knows the algorithm, what the anchor changes (they would have to rewrite the anchor too), and how a keyed MAC (HMAC with a key held in a KMS the database cannot read) changes the attacker's required access.

### Reflection

1. Same-transaction write or outbox: what does each do when the process crashes between the action and the audit write? 2. Why log *denied* attempts? 3. Where does the audit log live relative to the failure and the trust domain of the system it audits? 4. How do you retain an audit record that a tenant deletion happened without retaining the deleted personal data?

### Cleanup

`pg -c "DROP TABLE IF EXISTS audit_event CASCADE"`

---

## Lab 10: SSRF, webhook replay and token tampering

### Goal

Exploit server-side request forgery against a fake cloud metadata endpoint, replay a validly signed webhook for free credits, and tamper with signed tokens; then fix each (egress filtering with pinned resolution, signed timestamps with event-id deduplication, verify-before-trust) and prove the exploits fail.

### Setup

`start ""`. The "metadata service" is `127.0.0.1:9169` (it stands in for `169.254.169.254` or a cloud-internal endpoint; it returns fake keys).

### Tasks

1. **SSRF.** As `globex/mallory` call `POST /fetch` with `{"url":"http://127.0.0.1:9169/latest/meta-data/iam"}`. Record what comes back. Try variants an attacker uses to dodge a naive filter: a decimal address (`http://2130706433:9169/`), `http://127.1:9169/`, `http://localhost:9169/`, and a URL that **redirects** to the internal address (run `python3 -m http.server`-style redirector or a one-line handler on another port).
2. **Webhook replay.** Compute a valid signature for an event and replay it three times:
   ```sh
   B='{"id":"evt_1","tenant":"acme","amount":100}'
   S=$(printf '%s' "$B" | openssl dgst -sha256 -hmac whsec_lab_not_a_real_secret | awk '{print $NF}')
   for i in 1 2 3; do curl -s -XPOST $A/webhook -H "X-Signature: sha256=$S" -d "$B"; done
   curl -s $A/credits -H "Authorization: Bearer $(tok acme alice correct-horse-1)"
   ```
3. **Token tampering.** Decode your own token (`tenant.user.role.exp.mac`) and try: (a) change `member` to `admin` in the body and keep the MAC; (b) change the tenant; (c) drop the MAC; (d) extend `exp`; (e) replace the MAC with 64 zeros. Record the status of each.
4. Fix: restart with `FIX=ssrf,replay`. Rerun the SSRF variants and the replay (with the new signing rule: sign `timestamp + "." + body` and send `X-Timestamp`).
5. Implement the **webhook verification** in your language and write the four test cases: valid; bad signature; old timestamp (more than 5 minutes); duplicate event id.
6. Write the **egress policy** you would deploy for the fetcher: protocol allow-list, resolve once and connect to the resolved IP (pin it, so DNS rebinding cannot change the answer between check and use), block loopback, private, link-local and multicast ranges including their IPv6 forms and IPv4-mapped addresses, no redirects or re-validate each hop, size and time limits, run the fetcher in a network segment with no route to internal services, and require IMDSv2-style token headers on the metadata service.

### What to measure

What each SSRF variant returns; credits after the replay (should be 300 for three replays of a 100-credit event); the status code of every tampering attempt.

### Expected observations

* Task 1: the open API returns the fake `AccessKeyId`, `SecretAccessKey` and `Token`: the Capital One pattern in miniature (an SSRF-capable component reaching a credential endpoint with no session token). The decimal and short forms and `localhost` resolve to loopback and also work against the open API, which is why filters based on string matching fail; a redirector bypasses a check that validates only the first URL.
* Task 2: all three replays return `{"ok": true}` and credits become **300** from one valid payment event.
* Task 3: (a) body change: **401** (the MAC covers the body); (b) tenant change: **401**; (c) no MAC: **401**; (d) longer `exp`: **401**; (e) zero MAC: **401**. The signature proves authenticity of the *whole* token; none of the edits survive. What *does* survive is a token that is legitimately yours and valid for 15 minutes, which is why revocation and short lifetimes matter.
* Task 4: `/fetch` of every internal variant returns `{"error": "destination not allowed"}` because the check resolves the host and tests the resulting addresses (so decimal, short form and `localhost` are all caught), and the opener does not follow redirects. The second and third replays return **409 duplicate event**; a stale timestamp returns 400; credits stay at 100 (or at the first success).

### Break it

(a) Against the fixed API, attempt DNS rebinding in thought: a hostname that resolves to a public address at check time and to `127.0.0.1` at connect time. The reference checks `getaddrinfo` and then lets `urllib` resolve *again*, so it is vulnerable; describe the fix (resolve once, connect to the IP, set `Host` yourself) and implement it. (b) The webhook fix dedupes by event id in process memory: restart the server and replay an event inside the 5-minute window. Why must the seen-set be durable and shared across instances, and for how long must it be kept? (c) The reference compares MACs with `compare_digest`; show on paper the timing attack on a naive `==` comparison and why hashing both sides first mostly removes the signal.

### Reflection

1. Why does IMDSv2 (a `PUT` to obtain a session token, with a hop limit) break simple SSRF? 2. Which of the three bugs would a perimeter WAF catch, and which can only be fixed by design? 3. What is the right response when a webhook secret leaks: sequence the steps, including the overlap window (README section 7). 4. What belongs in the audit log for each of these?

### Cleanup

`pkill -f vuln_api.py`

---

## Tool requests

Wanted `sdm` features. Not used above; do not rely on them.

* `sdm load http --body-template FILE` with per-request variables (`{{seq}}`, `{{random_user}}`) and a `--list FILE` mode, so credential-stuffing, enumeration and per-tenant key rotation can be driven without shell loops; and `--header-file` with one header per request for per-tenant tokens in one run.
* `sdm load http --source-ip-pool` (or a documented way to bind several local addresses) to emulate many clients for per-IP limiter tests.
* `sdm gen tenants --count N --skew zipf:S` producing tenants, users, API keys (hashed) and invoices with a heavy-tailed tenant size, for isolation and noisy-neighbor labs at scale.
* `sdm util pwhash --algo argon2id|scrypt|bcrypt|pbkdf2 --params ...` to time password hashes without Docker or language runtimes.
* `sdm util hmac` (HMAC-SHA256 hex of stdin with `--key`) and `sdm util jwt decode|verify` for the signing exercises, instead of `openssl dgst`.
* `sdm backend --fail-mode` variants for slow-loris style behavior and a response-body-size knob for bandwidth-exhaustion drills.
* `sdm proxy` fault `tls_downgrade`/`inject_header` for mTLS and header-trust tests.
