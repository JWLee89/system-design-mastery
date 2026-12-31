# Module 03: Data modeling and database design (ERDs and trade-offs)

Companion files: `labs.md` (Labs 1-8), `project.md` (the marketplace schema project), `drills.md` (estimation and
reasoning drills), `review.md` (self-check and interview prompts). All SQL is PostgreSQL 16 unless stated.
Exercises are language-agnostic (SQL, `psql`, `sdm`, shell); Rust appears only to illustrate mechanisms.

## 1. Why it matters

A schema is the only part of a system you cannot rewrite in a quarter. Services get replaced, queues get swapped,
caches come and go; the tables hold years of rows that other teams, dashboards, exports and auditors depend on.
Bad models fail in specific, repeatable ways:

* **Anomalies.** A customer's address is stored on 40 million order rows; support updates one. Now "the address"
  has 3 values and no authority. This is an update anomaly, and it is a modeling bug, not an application bug.
* **Unenforceable invariants.** "A room cannot be booked twice for overlapping times" lives in application code.
  Two concurrent requests pass the check and both insert. You find out when two guests arrive at one door.
* **Accidental quadratic costs.** A comment tree stored as `parent_id` is fine until product asks for "all replies
  under this post, with counts", and the query becomes a 12-level recursive CTE over a hot table.
* **Write amplification.** A random UUIDv4 primary key on a 500 GB table means every insert dirties a random leaf
  page of every index, WAL volume is a multiple of what the data needs, and the buffer cache hit ratio collapses
  once the index outgrows RAM.
* **Migrations that take the site down.** `ALTER TABLE ... ADD COLUMN ... NOT NULL DEFAULT f()` on a 2 TB table,
  or `CREATE INDEX` without `CONCURRENTLY`, holds locks that queue every other query behind them.
* **Silent data corruption.** Money stored as `float`, timestamps stored without zone, `NULL` meaning four
  different things, a soft-deleted row that still satisfies a `UNIQUE` constraint.

The staff-level skill is not memorizing normal forms. It is: derive the model from invariants and access
patterns, state what each decision costs in bytes, locks, and query shapes, and know the migration path out of
every decision you make. This module teaches a repeatable process and then exercises it on seven realistic
domains and on a real 10M-order dataset.

## 2. Mental model: three levels, two forces

```mermaid
flowchart LR
  R[Requirements and invariants] --> C[Conceptual model<br/>entities, relationships, business rules]
  C --> L[Logical model<br/>relations, keys, normal form, constraints]
  L --> P[Physical model<br/>types, indexes, partitions, tablespaces, row layout]
  A[Access patterns and volumes] --> L
  A --> P
  P --> M[Migrations and evolution]
  M -.feedback.-> R
```

| Level | Audience | Contains | Does not contain | Typical artifact |
|---|---|---|---|---|
| Conceptual | domain experts, product | entities, relationships, cardinality, optionality, rules in words | keys, types, indexes | ERD with names only; glossary |
| Logical | engineers, DBAs | relations, attributes, PK/FK/UNIQUE/CHECK, normal form, nullability | engine-specific storage | ERD with keys and cardinality; FD list |
| Physical | the database engine | data types, index choice, fillfactor, partitioning, TOAST, column order, DDL | business prose | DDL, index plan, `EXPLAIN` evidence |

Two forces pull against each other. **Integrity** pushes toward one fact in one place (normalization,
constraints). **Access cost** pushes toward having the answer already assembled (denormalization, indexes,
precomputation). A good design starts at maximum integrity, measures the real access patterns, and then
spends integrity deliberately, one documented decision at a time, buying back correctness with a mechanism
(constraint, trigger, CDC, periodic reconciliation).

The process used throughout this module:

1. Write invariants as sentences ("a booking's time range never overlaps another confirmed booking for the same room").
2. Draw the conceptual ERD. Resolve every many-to-many into an associative entity. Ask "what is the identity of this thing?"
3. Normalize to BCNF (or 3NF) on paper. List FDs explicitly.
4. Build an **access-pattern table**: query, frequency, latency target, rows touched, read/write. This is the input to physical design.
5. Choose types, keys, constraints, and indexes. Estimate size with a formula, not a guess.
6. Denormalize only where a named query misses its target, and record the consistency mechanism.
7. Write the migration path for the three most likely requirement changes.

## 3. Entities, relationships, and reading ERDs

### 3.1 Vocabulary

* **Entity**: a thing with identity that the business tracks (a `customer`, an `order`). Becomes a table.
* **Attribute**: a fact about one entity. Single-valued attributes become columns; multi-valued attributes become a child table (or an array/JSONB, deliberately).
* **Relationship**: an association between entities. Described by **cardinality** (how many) and **optionality** (zero or at least one).
* **Weak entity**: cannot be identified without its owner (`order_item` identified by `(order_id, line_no)`). Its PK includes the owner's PK; the FK is part of the key. This is an **identifying relationship**.
* **Associative entity** (junction): resolves many-to-many and carries the relationship's own attributes (`enrollment` has `grade`; `order_item` has `quantity`, `unit_price`). Treat it as a first-class entity: it has its own lifecycle and often its own surrogate key later.
* **Identifying vs non-identifying**: identifying means the child's PK contains the parent's key (solid line in crow's foot). Non-identifying means the child has an ordinary FK column (dashed line).

### 3.2 Crow's foot notation in Mermaid

```mermaid
erDiagram
  CUSTOMER ||--o{ ORDER : places
  ORDER ||--|{ ORDER_LINE : contains
  PRODUCT ||--o{ ORDER_LINE : "appears in"
  CUSTOMER {
    bigint id PK
    text email UK
  }
  ORDER {
    bigint id PK
    bigint customer_id FK
  }
  ORDER_LINE {
    bigint order_id PK, FK
    int line_no PK
    bigint product_id FK
    int quantity
  }
  PRODUCT {
    bigint id PK
    text sku UK
  }
```

Read each side as "at least / at most" from the far end:

| Mermaid marker | Meaning at that end | Reading |
|---|---|---|
| `\|\|` | exactly one | mandatory single |
| `o\|` | zero or one | optional single |
| `\|{` | one or many | mandatory many |
| `o{` | zero or many | optional many |
| `--` | identifying relationship | child PK includes parent key |
| `..` | non-identifying | ordinary FK |

`CUSTOMER ||--o{ ORDER` reads: each order has exactly one customer; each customer has zero or more orders.
How you translate the markers to DDL is mechanical, and you must be able to do it without thinking:

| ERD fact | DDL consequence |
|---|---|
| one-to-many, many side mandatory parent | FK column `NOT NULL` on the many side |
| zero-or-one parent | FK column nullable |
| one-to-one | FK on one side with `UNIQUE` (or shared PK) |
| mandatory child (`\|{`) | **not expressible** with plain constraints (a parent with no child is representable); needs a deferred constraint trigger or application transaction discipline |
| many-to-many | junction table with composite PK of both FKs |
| identifying | composite PK `(parent_id, child_discriminator)` |

The "at least one child" case is the instructive one: relational DDL expresses "at most" well and "at least" poorly. When
you draw `||--|{` for `order` to `order_line`, you are stating an invariant the database will not enforce unless you do extra
work. A design document should say which invariants are enforced by the schema and which by process.

### 3.3 Cardinality traps

* **The relationship over time.** "Employee belongs to one department" is 1:N today and M:N with history tomorrow. If any history is plausible, model an associative entity with `valid_from/valid_to` from day one.
* **Optionality is nullability**, and NULL means "unknown" or "not applicable" in SQL three-valued logic. `WHERE col <> 'x'` silently drops NULL rows. Every nullable column is a design decision.
* **1:1 is usually a smell**: either the same entity split for a reason (large rarely-read columns, differing security, different write rates: all legitimate physical reasons) or a missed supertype/subtype.
* **Supertype/subtype** (`vehicle` with `car`, `truck`): three mappings: single table with discriminator and nullable columns (simple, sparse, weak constraints), class-table inheritance (shared PK, one table per subtype, joins), concrete-table (one table per subtype, no shared parent, no FK target). Choose by whether other tables need to reference "any vehicle" (needs the shared parent).

## 4. Normalization, mechanically

### 4.1 Functional dependencies and anomalies

A **functional dependency** `X -> Y` holds in a relation if any two rows agreeing on `X` agree on `Y`. FDs are a
statement about the **business domain**, not about the sample data; you cannot infer them from rows, only refute
them. A **superkey** is a set whose closure `X+` is all attributes; a **candidate key** is a minimal superkey.
The **closure** `X+` is computed by repeatedly applying FDs whose left side is contained in the current set.

Anomalies in a table `orders_flat(order_id, customer_id, customer_name, product_id, qty, unit_price)` where one
row per line item:

* **Update**: change a customer's name, update N rows or get inconsistency.
* **Insert**: cannot record a customer with no orders (or must invent a null order).
* **Delete**: deleting the last line of an order deletes the only record of the customer's name.

### 4.2 The normal forms in one table

| Form | Requirement (assuming the previous) | Violation example |
|---|---|---|
| 1NF | atomic values, no repeating groups, each row identifiable | `phones = '555-1, 555-2'`; columns `phone1, phone2, phone3` |
| 2NF | no non-key attribute depends on a **proper subset** of a candidate key | `(order_id, product_id) -> qty` but `product_id -> product_name` |
| 3NF | for every nontrivial `X -> A`: `X` is a superkey **or** `A` is a prime attribute (part of some candidate key) | `order_id -> customer_id -> customer_name` (transitive) |
| BCNF | for every nontrivial `X -> A`: `X` is a superkey | `zip -> city` when `zip` is not a key |
| 4NF | no nontrivial multivalued dependency `X ->> Y` unless `X` is a superkey | employee with independent skills and languages in one table |
| 5NF | every join dependency is implied by candidate keys | three-way relation that is exactly the join of its three binary projections |

"The key, the whole key, and nothing but the key" gets you to roughly 3NF; BCNF closes a corner case.

### 4.3 Worked decomposition with checks

Relation `R(o, c, n, p, q, u)`: `o` order, `c` customer, `n` customer name, `p` product, `q` quantity, `u` catalog unit
price. FDs: `o -> c`, `c -> n`, `{o,p} -> q`, `p -> u`.

1. Closure of `{o,p}`: `{o,p}+ = {o,p,c,n,q,u}`, all attributes, and neither `o+ = {o,c,n}` nor `p+ = {p,u}` is. So the only candidate key is `{o,p}`.
2. 2NF violations: `o -> c` (and `n`), `p -> u` depend on part of the key.
3. 3NF violation: `c -> n` where `c` is not a key and `n` is not prime.
4. Decompose on a violating FD `X -> Y`: `R1 = X ∪ Y`, `R2 = R \ Y`. Apply repeatedly:
   * on `p -> u`: `Product(p, u)` and `R(o, c, n, p, q)`
   * on `c -> n`: `Customer(c, n)` and `R(o, c, p, q)`
   * on `o -> c`: `Order(o, c)` and `OrderLine(o, p, q)`
5. **Lossless-join check** (binary decomposition): `R1 ∩ R2 -> R1` or `R1 ∩ R2 -> R2` must hold. At the first split `R1 ∩ R2 = {p}`, and `p -> u` means `p` determines all of `R1`: lossless. Each later split is the same shape. A join of the four result tables reproduces exactly the original rows; none spurious.
6. **Dependency-preservation check**: every original FD must be derivable from the FDs of the projections. `o -> c` lives in `Order`, `c -> n` in `Customer`, `p -> u` in `Product`, `{o,p} -> q` in `OrderLine`. All preserved, so every FD can be enforced by a single-table `PRIMARY KEY`.

The snippet below computes closures and lists BCNF violations. It is the algorithm you run on paper.

```rust
use std::collections::BTreeSet;

type Attrs = BTreeSet<char>;

struct Fd {
    lhs: Attrs,
    rhs: Attrs,
}

fn set(s: &str) -> Attrs {
    s.chars().collect()
}

fn fd(l: &str, r: &str) -> Fd {
    Fd { lhs: set(l), rhs: set(r) }
}

/// Attribute closure X+ under a set of FDs: repeat until no FD adds anything.
fn closure(x: &Attrs, fds: &[Fd]) -> Attrs {
    let mut out = x.clone();
    loop {
        let before = out.len();
        for f in fds {
            if f.lhs.is_subset(&out) {
                out.extend(f.rhs.iter().copied());
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// An FD X -> Y violates BCNF if it is non-trivial and X is not a superkey.
fn bcnf_violations<'a>(rel: &Attrs, fds: &'a [Fd]) -> Vec<&'a Fd> {
    fds.iter()
        .filter(|f| !f.rhs.is_subset(&f.lhs) && closure(&f.lhs, fds) != *rel)
        .collect()
}

fn show(a: &Attrs) -> String {
    a.iter().collect()
}

fn main() {
    let rel = set("ocnpqu");
    let fds = vec![fd("o", "c"), fd("c", "n"), fd("op", "q"), fd("p", "u")];
    println!("{{o,p}}+ = {}", show(&closure(&set("op"), &fds)));
    println!("{{o}}+   = {}", show(&closure(&set("o"), &fds)));
    for v in bcnf_violations(&rel, &fds) {
        println!("violation: {} -> {}", show(&v.lhs), show(&v.rhs));
    }
}
```

Output: `{o,p}+ = cnopqu`, `{o}+ = cno`, then violations `o -> c`, `c -> n`, `p -> u`.

**Semantics decide the FDs.** In the worked example `p -> u` holds for the *current catalog price*. The price a
customer **paid** is a different attribute: `{o,p} -> paid_unit_price`, which is correctly stored on `OrderLine`.
Normalizing it away into `Product` is a classic correctness bug (history rewrites itself when a price changes). The
decision "is this a reference to current state or a snapshot of a past fact?" recurs in every domain below.

### 4.4 BCNF is not free: the dependency-preservation counter-example

`Address(street, city, zip)` with `{city, street} -> zip` and `zip -> city`. Candidate keys: `{city, street}` and
`{street, zip}`. Every attribute is prime, so the relation is in 3NF. But `zip -> city` has a non-superkey
left side, so it violates BCNF. Decompose on `zip -> city`: `ZipCity(zip, city)` and `ZipStreet(zip, street)`.
The join is lossless (`{zip}` is a key of `ZipCity`), but `{city, street} -> zip` is **not preservable**: it spans
both tables, so no single-table constraint can enforce it; you need a trigger or an assertion-like check, or you
keep the 3NF design and accept the `zip -> city` redundancy. This is why practitioners target 3NF and go to BCNF
only when the dependency is preserved or the redundancy actually hurts. A 3NF decomposition that is lossless and
preserves dependencies always exists (the synthesis algorithm, Bernstein 1976); a BCNF one that preserves
dependencies does not always exist.

### 4.5 4NF and 5NF, briefly

**4NF.** `EmployeeSkillLanguage(emp, skill, lang)` where skills and languages are independent facts about an
employee. A person with 3 skills and 2 languages needs 6 rows (a cross product); adding a language means adding 3
rows. The multivalued dependencies `emp ->> skill` and `emp ->> lang` are the cause. Split into `(emp, skill)` and
`(emp, lang)`. Row count grows as `S + L` instead of `S x L`.

**5NF.** A relation that is the join of three pairwise projections but is not reducible to two (agent-company-product
where "agent sells company's product" is only true when all three pairwise relations hold). It is rare and arises
when a business rule says the ternary fact is *derivable* from the binary ones. If the ternary fact is
independently asserted (a contract that names all three), the ternary table is the correct model and decomposing
it would lose information. Do not mechanically normalize past BCNF; ask what the business rule says.

## 5. Deliberate denormalization

### 5.1 When it is justified

Denormalize when **all** hold: (a) a named, frequent query misses its latency target after indexing and query
tuning; (b) the cost is a join or an aggregate over a large fan-in that cannot be made cheap; (c) staleness or
duplicated-write cost is acceptable and bounded; (d) you can state the mechanism that keeps copies consistent.

### 5.2 Patterns and their consistency mechanisms

| Pattern | Example | Keep consistent by | Failure mode | Choose when |
|---|---|---|---|---|
| Copied column (snapshot) | `order.shipping_address` jsonb copied at purchase | not applicable: it is a historical fact, intentionally frozen | confusing it with reference data | the past must not change |
| Copied column (cache) | `order_item.product_title` for display | trigger or app write on product update; or accept staleness | drift if one writer forgets | joins on hot list pages |
| Counter column | `post.like_count` | same-transaction `UPDATE ... SET n = n + 1`; or periodic recount | hot-row lock contention; drift on bugs | read:write ratio high |
| Summary table | `daily_sales(day, seller_id, revenue_minor)` | upsert in transaction, or batch job, or CDC consumer | lost updates on retries; late data | dashboards, billing |
| Materialized view | `CREATE MATERIALIZED VIEW ...` | `REFRESH MATERIALIZED VIEW [CONCURRENTLY]`; needs a unique index for `CONCURRENTLY` | full recompute cost; staleness window | analytic aggregates tolerating minutes of lag |
| Pre-joined wide table | `orders_wide` for reporting | CDC pipeline or nightly rebuild | schema drift, backfill cost | OLAP, not OLTP |
| Array/JSONB child list | `order.line_items jsonb` | rewritten with the parent | cannot FK, cannot index cheaply, partial update rewrites whole value | the children are only ever read with the parent and never queried alone |

### 5.3 Consistency mechanisms compared

| Mechanism | Latency of consistency | Failure modes | Notes |
|---|---|---|---|
| Same-transaction app write | zero | forgotten in one code path; second service bypasses | needs a single write path |
| Database trigger | zero | hidden logic; bulk-load slowdown; ordering between triggers | covers all writers including `psql` |
| Materialized view refresh | refresh period | `REFRESH` takes `ACCESS EXCLUSIVE` unless `CONCURRENTLY`; concurrent refresh needs a unique index and is slower | simple and auditable |
| CDC (logical replication / WAL consumer) | sub-second to seconds | consumer lag, ordering across tables, replays must be idempotent | decouples cost from the write path |
| Periodic reconciliation | the period | drift between runs | always add it: it detects the other four failing |

**Counter-example: the hot counter.** `UPDATE posts SET like_count = like_count + 1 WHERE id = $1` takes a row
lock held until commit. At 5,000 likes/s on one viral post with 2 ms transactions, the row can sustain at most about
`1 / 0.002 = 500` updates/s, so requests queue and latencies explode. Each update also writes a new tuple version
(Postgres MVCC), producing dead tuples at the same rate. Fixes: shard the counter (`N` rows per post, sum on read),
batch increments in memory or in a queue, or compute from the `likes` table with a periodic summary. Measure
this in Lab 2.

## 6. Keys

### 6.1 Natural versus surrogate

| Property | Natural key (email, ISBN, SKU) | Surrogate key (identity, UUID) |
|---|---|---|
| Meaning | business-defined | none |
| Stability | changes when the business changes it (email, SKU reformatting) | never changes |
| Size | often wide (text) | 8 or 16 bytes |
| FK propagation | every referencing table copies the wide value; updating needs `ON UPDATE CASCADE` | cheap, stable |
| Duplicate protection | inherent | **none**; you must add `UNIQUE` on the natural key |
| Verdict | keep as `UNIQUE NOT NULL` alternate key | use as PK by default |

The commonly missed rule: a surrogate PK without a `UNIQUE` constraint on the natural key means the table can
contain two rows for the same real-world thing. Always do both.

### 6.2 bigint identity versus UUIDv4 versus UUIDv7/ULID

| Property | `bigint GENERATED ALWAYS AS IDENTITY` | UUIDv4 | UUIDv7 (RFC 9562) | ULID |
|---|---|---|---|---|
| Size | 8 B | 16 B | 16 B | 16 B binary, 26 chars text |
| Order | monotonic per sequence | random | time-ordered (ms) + random | time-ordered (ms) + random |
| Generated by | database | anywhere | anywhere | anywhere |
| Index insert locality | rightmost leaf | random leaf | near-rightmost | near-rightmost |
| Leaks | row count and growth rate | nothing | creation time (ms) | creation time |
| Enumeration attacks | guessable | resistant | resistant in the random bits | resistant |
| Merge across shards | collisions unless ranges/prefix | safe | safe | safe |
| Postgres 16 support | native | `gen_random_uuid()` built in | no built-in generator (native `uuidv7()` arrives in PG 18); generate in app or SQL function | extension or app |

**Why locality matters: the mechanism.** A Postgres B-tree leaf page is 8,192 bytes. With sequential keys all
inserts hit the rightmost leaf; when it fills, it splits with a special case that leaves the old page
about 90% full (the default leaf `fillfactor`), and the hot page stays in cache. With random keys an insert lands
on a uniformly random leaf. Consequences:

1. **Cache.** Once the index exceeds `shared_buffers` plus the OS cache, each insert is likely a cache miss (a read I/O) on the target leaf.
2. **Page splits.** Steady-state random insertion leaves leaf pages about `ln 2 ~ 69%` full, so the index is roughly 30% bigger than a sequentially filled one before key width is considered.
3. **WAL amplification.** After each checkpoint, the first modification of a page logs a full 8 KB page image (`full_page_writes = on`). Sequential inserts dirty a handful of pages per checkpoint; random inserts dirty a large fraction of all leaf pages, so a few-hundred-byte logical change can emit up to 8 KB of WAL. `wal_compression` mitigates this at CPU cost.
4. **Every secondary index and every FK that references the key** carries the 16-byte value too.

Size estimate for a 10M-row primary key index (approximate): index entry is an 8-byte header plus the key (8 B bigint
or 16 B UUID, each already aligned) plus a 4-byte line pointer: 20 B for bigint, 28 B for UUID. Usable page space is
about 8,150 B. At 90% fill: bigint is about 366 entries/page, so about 27,300 pages, about 214 MB. UUIDv7 sequential
about 262 entries/page, about 38,200 pages, about 300 MB. UUIDv4 at about 69% fill about 200 entries/page, about
50,000 pages, about 390 MB. The ratio v4 : bigint of about 1.8x is the number to reproduce in Lab 3 (measure with
`pg_relation_size('orders_pkey')`; fresh `REINDEX` gives the best case, so compare after incremental insert).

UUIDv7 layout: 48-bit Unix-ms timestamp, 4-bit version `7`, 12 random bits, 2-bit variant `10`, 62 random bits.
Within one millisecond, ordering is random unless you implement a monotonic counter in `rand_a`. A generator:

```rust
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{SystemTime, UNIX_EPOCH};

/// Std-only entropy: RandomState is seeded from the OS per instance.
fn rand64() -> u64 {
    let mut h = RandomState::new().build_hasher();
    h.write_u64(0x9E37_79B9_7F4A_7C15);
    h.finish()
}

/// UUIDv7 (RFC 9562): 48-bit unix ms | ver=7 | 12 bits rand_a | var=0b10 | 62 bits rand_b.
fn uuid_v7(unix_ms: u64, r1: u64, r2: u64) -> u128 {
    let ts = (unix_ms as u128 & 0xFFFF_FFFF_FFFF) << 80;
    let ver = 0x7u128 << 76;
    let rand_a = ((r1 & 0xFFF) as u128) << 64;
    let var = 0b10u128 << 62;
    let rand_b = (r2 & 0x3FFF_FFFF_FFFF_FFFF) as u128;
    ts | ver | rand_a | var | rand_b
}

fn fmt(u: u128) -> String {
    let h = format!("{u:032x}");
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

fn main() {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
    let a = uuid_v7(ms, rand64(), rand64());
    let b = uuid_v7(ms + 1, rand64(), rand64());
    println!("{}\n{}", fmt(a), fmt(b));
    assert!(a < b, "later millisecond sorts after: index inserts stay right-leaning");
    assert_eq!((a >> 76) & 0xF, 7);
}
```

(The entropy source is for illustration; production code uses a CSPRNG.) For Lab 3 you can generate v7 values
in SQL by overlaying a timestamp on `gen_random_uuid()` bytes; the lab gives the function.

**Sequence caveats that bite.** (1) Sequences are not transactional: rolled-back inserts leave gaps. (2) Commit
order is not id order: transaction A takes id 100, B takes 101, B commits first. A consumer that polls
`WHERE id > last_seen` can read 101, advance its cursor, and **permanently skip 100**. Use a logical-decoding
slot, an outbox with a txid-based fence, or a lag margin. (3) Do not expose sequential ids when row counts are
sensitive (competitors can estimate your order volume from two orders a day apart).

### 6.3 Row layout and column order

A heap tuple has a 23-byte header (padded to 24), plus a 4-byte line pointer. Columns are aligned to their type's
alignment (8 for `bigint`/`timestamptz`/`float8`, 4 for `int`, 2 for `smallint`, 1 for `boolean`). Declaring
`(a boolean, b bigint, c boolean, d bigint)` costs `24 + 1 + 7 pad + 8 + 1 + 7 pad + 8 = 56` B of tuple; ordering
`(b, d, a, c)` costs `24 + 8 + 8 + 1 + 1 = 42`, rounded to 48. A 14% saving at no cost, multiplied by billions of
rows. Rule: wide fixed types first, then smaller, then variable-length (`text`, `jsonb`, `numeric`) last. Put
NOT NULL columns before nullable ones (the null bitmap is only present if any column is NULL in the row).

## 7. Constraints as documentation that executes

| Constraint | Documents | Example | Cost / caveat |
|---|---|---|---|
| `NOT NULL` | the attribute is mandatory | `email text NOT NULL` | none; add early, because adding later needs a validation scan |
| `PRIMARY KEY` | identity | `PRIMARY KEY (order_id, line_no)` | creates a unique index |
| `UNIQUE` | alternate key | `UNIQUE (tenant_id, slug)` | unique index; NULLs are distinct (PG 15+ has `NULLS NOT DISTINCT`) |
| `FOREIGN KEY` | the relationship | `REFERENCES orders(id) ON DELETE RESTRICT` | **Postgres does not index the referencing column**; a parent delete scans the child unless you add an index |
| `CHECK` | domain rule on one row | `CHECK (quantity > 0)` | single-row only, no subqueries |
| `EXCLUDE` | no overlap | below | needs GiST (and `btree_gist` for scalar `=`) |
| Partial unique index | conditional uniqueness | `UNIQUE (email) WHERE deleted_at IS NULL` | not a constraint object; cannot be an FK target |
| Deferred constraint trigger | cross-row invariants | ledger balances to zero | runs at commit; adds latency |

```sql
CREATE EXTENSION IF NOT EXISTS btree_gist;

CREATE TABLE bookings (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  room_id     bigint      NOT NULL REFERENCES rooms(id),
  guest_id    bigint      NOT NULL REFERENCES guests(id),
  during      tstzrange   NOT NULL,
  status      text        NOT NULL CHECK (status IN ('held','confirmed','cancelled')),
  CHECK (NOT isempty(during) AND lower_inf(during) = false AND upper_inf(during) = false),
  EXCLUDE USING gist (room_id WITH =, during WITH &&) WHERE (status IN ('held','confirmed'))
);
```

The exclusion constraint turns "no double booking" from a race-prone application check into an atomic
database guarantee: concurrent inserts for overlapping ranges serialize on the GiST index entry, one commits and
the other fails with SQLSTATE `23P01` (`exclusion_violation`). Ranges `[)` (inclusive start, exclusive end) make
back-to-back bookings (checkout 11:00, check-in 11:00) non-overlapping.

**Why constraints beat application checks.** Under `READ COMMITTED`, `SELECT` then `INSERT` is a
time-of-check/time-of-use race: both sessions see no conflict. Application locks help only for one process; the
constraint covers every writer, every migration script and every future service. The price is that constraint
violations are a normal control-flow outcome that the application must handle (retry or return 409).

**Cross-tenant FK leak.** With a shared-table tenancy model, `child.project_id REFERENCES projects(id)` does not
prevent a row of tenant A pointing at a project of tenant B. Fix: make tenant part of the key:
`UNIQUE (tenant_id, id)` on `projects` and `FOREIGN KEY (tenant_id, project_id) REFERENCES projects (tenant_id, id)`.

## 8. Money, time, deletion, history, state

### 8.1 Money

* Store **integer minor units** plus an ISO-4217 currency code: `amount_minor bigint, currency char(3)`. `bigint` holds up to about 9.2e18, enough for any real balance in the smallest unit.
* Minor-unit exponents vary: JPY has 0, USD 2, KWD 3 decimals; store the exponent in a `currencies` table rather than assuming 100.
* `numeric(p,s)` is exact and acceptable (slower, variable length); `float`/`double precision` is not (0.1 + 0.2 != 0.3). The `money` type depends on the `lc_monetary` locale and is single-currency; avoid it.
* Never sum across currencies. Put `currency` in every unique key or check that matters (`CHECK` and composite FK to the account's currency).
* Rounding is a business rule: decide where it happens (per line vs per order), the mode (half-up, banker's), and document it. Tax and discount allocation must make `sum(line parts) = total` exactly: allocate the remainder (largest-remainder method), do not round independently.

### 8.2 Time

| Type | Stores | Use for |
|---|---|---|
| `timestamptz` | an instant (internally UTC, 8 B) | all event times: created, paid, shipped |
| `timestamp` | wall-clock without zone | almost never; only for "local time, zone-independent" fields |
| `date` | calendar date | birthdays, business dates |
| `tstzrange` / `daterange` | interval | bookings, validity periods |
| `interval` | duration | SLAs |

Rules: store instants in `timestamptz`; store the user's zone name (`Europe/Berlin`, not an offset) as separate data when
you need local-time semantics (a recurring 09:00 meeting must stay 09:00 local across DST: store local time +
zone, expand to instants when materializing). Distinguish **event time** (when it happened, supplied by the producer) from
**processing time** (when we recorded it, `now()`). Keep both for anything ingested asynchronously; analytics
should use event time and tolerate late arrivals (see the IoT model).

### 8.3 Bitemporal modeling and effective dating

* **Valid time**: when a fact was true in the world. **Transaction time**: when the database knew it.
* *Effective dating* (valid time only): `price(product_id, amount_minor, valid_from, valid_to)`, with an exclusion constraint so a product has no overlapping periods.
* *Bitemporal*: adds `recorded_from, recorded_to`. This answers "what did we believe on 1 March about the price in effect on 15 February?", which is exactly the question in a billing dispute or a regulatory audit. Corrections never update in place: they close the old assertion (`recorded_to = now()`) and insert a new one.

```sql
CREATE TABLE product_price (
  product_id   bigint      NOT NULL REFERENCES products(id),
  amount_minor bigint      NOT NULL CHECK (amount_minor >= 0),
  currency     char(3)     NOT NULL,
  valid        tstzrange   NOT NULL,                -- valid time
  recorded     tstzrange   NOT NULL DEFAULT tstzrange(now(), NULL),  -- transaction time
  EXCLUDE USING gist (product_id WITH =, currency WITH =, valid WITH &&, recorded WITH &&)
);
```

The 4-way exclusion encodes "at any (valid, recorded) point there is exactly one price". Cost: every read needs
two time predicates; hide them behind views (`current_price`, `price_as_of(valid, recorded)`).

### 8.4 Soft delete versus archival versus hard delete

| Approach | Strengths | Weaknesses | Use when |
|---|---|---|---|
| `deleted_at timestamptz` | undo is trivial; keeps FKs valid | every query needs the predicate (forget once = leak); unique constraints break (needs partial unique index); table bloat; GDPR erasure is not satisfied | user-visible "trash" with restore |
| Move to `*_archive` table (trigger or job) | hot table stays small; indexes smaller | referential integrity across tables is lost; two schemas to keep in sync | compliance retention for old data |
| Hard delete + audit/event log | simplest live table; erasure possible | no undo except from log | most entities |
| Tombstone with scrubbed PII | keeps FKs and aggregates; satisfies erasure | cannot restore | users with legal erasure obligations |

If you soft-delete, enforce the predicate centrally (a view `active_orders`, or RLS), and use
`CREATE UNIQUE INDEX ON users (lower(email)) WHERE deleted_at IS NULL`.

### 8.5 Audit and history

* **Row-version history table** (trigger copies old row to `x_history` with `operation, changed_at, changed_by`). Simple, complete, doubles write cost.
* **Event/append-only log** with state derived from it (event sourcing). Strong audit; queries on current state need projections.
* **Temporal tables** via range columns (above), best when the business queries history.
* Audit log in JSONB (`before`, `after`): flexible, cheap to write, hard to query by column.
* Whatever you use: the actor (`changed_by`) must be passed to the database (`SET LOCAL app.user_id = ...` read in the trigger) or the history is useless.

### 8.6 State machines in the schema

Encode allowed states with a `CHECK` or enum, and allowed **transitions** with either (a) a transition table with a
composite FK or (b) a trigger. The composite-FK pattern is enforceable without triggers:

```sql
CREATE TABLE order_transitions (from_status text, to_status text, PRIMARY KEY (from_status, to_status));
INSERT INTO order_transitions VALUES
 ('pending','paid'),('pending','cancelled'),('paid','shipped'),('paid','refunded'),
 ('shipped','delivered'),('delivered','refunded');

CREATE TABLE order_status_log (
  order_id    bigint      NOT NULL,
  seq         int         NOT NULL,
  status      text        NOT NULL,
  prev_status text,
  at          timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (order_id, seq),
  FOREIGN KEY (prev_status, status) REFERENCES order_transitions (from_status, to_status),
  CHECK ((seq = 1) = (prev_status IS NULL))
);
```

Use `UPDATE orders SET status = $new WHERE id = $1 AND status = $old` (optimistic compare-and-set) so concurrent
transitions cannot both succeed; the row count (0 or 1) tells you who won. Enums are cheap but values cannot be removed, and a value added by `ALTER TYPE ... ADD VALUE` cannot be used until the adding transaction commits (before PG 12 the command could not run inside a transaction block at all); a lookup table or `text + CHECK` is easier to evolve.

## 9. Structural patterns and their trade-offs

### 9.1 Hierarchies

Five encodings for a tree of N nodes with depth D:

| Model | Storage | Subtree query | Ancestors query | Insert leaf | Move subtree | Integrity |
|---|---|---|---|---|---|---|
| Adjacency list (`parent_id`) | N rows | recursive CTE, O(subtree) with index on `parent_id` | recursive CTE O(D) | O(1) | O(1) (change one `parent_id`) | FK; cycles need a check |
| Materialized path (`path text`/`ltree`) | N rows, path length O(D) | prefix scan / GiST on ltree, O(log N + k) | split the path, O(D) | O(1) | rewrite every descendant path, O(subtree) | path can disagree with parent |
| Nested sets (`lft, rgt`) | N rows | range scan `lft BETWEEN`, O(log N + k) | `lft < x AND rgt > x` | renumber O(N) rows | renumber O(N) | hard to enforce |
| Closure table `(ancestor, descendant, depth)` | `sum(depth_i + 1)` rows = N x (avg depth + 1) | indexed lookup O(log N + k) | indexed lookup | insert D+1 rows | delete and reinsert paths O(subtree x D) | FK to nodes; maintainable by trigger |
| Hybrid (adjacency + closure/path) | both | fast | fast | O(D) | O(subtree) | adjacency is the source of truth |

Closure table size: for 1M nodes with mean depth 10, about 11M rows at about 40 B each in heap plus two indexes,
about 1 GB total, versus about 90 MB for the 1M-row adjacency table. You pay roughly 10x storage to turn recursion
into an index lookup. Lab 4 measures both on a 1M-node tree. Cycle protection for adjacency: recursive CTEs need
`CYCLE id SET is_cycle USING path` (PG14+) or a depth guard, otherwise a bad row creates an infinite loop.

```sql
WITH RECURSIVE subtree AS (
  SELECT id, parent_id, 0 AS depth FROM category WHERE id = $1
  UNION ALL
  SELECT c.id, c.parent_id, s.depth + 1
  FROM category c JOIN subtree s ON c.parent_id = s.id
) SELECT * FROM subtree;
```

Choose adjacency for shallow trees queried locally (comments, 3-level categories); closure or ltree when subtree
aggregation is on the hot path and moves are rare (org charts, category browsing with counts); avoid nested sets for
anything written often.

### 9.2 Many-to-many

Junction table with composite PK `(a_id, b_id)`; add a second index on `(b_id, a_id)` so both directions
are covered. If the relationship acquires attributes or a lifecycle, give it a surrogate key and treat it as an
entity (`membership`, `enrollment`, `order_item`). Multi-valued attribute on one side only (tags, 3-10 values,
never queried inversely): `text[]` with a GIN index is defensible; it is not a junction table's replacement when you need
FKs, tag renames or per-tag attributes.

### 9.3 Polymorphic associations and the FK problem

`comments(commentable_type, commentable_id, ...)` pointing to posts, photos or products cannot declare an FK
because an FK targets exactly one table. Consequences: orphans after deletes, no cascades, no join planner help,
and the type string becomes a hidden coupling.

| Option | Integrity | Query simplicity | Cost |
|---|---|---|---|
| Type + id columns (no FK) | none; use periodic orphan scans | simple | cheap, fragile |
| One nullable FK per target + `CHECK (num_nonnulls(post_id, photo_id, product_id) = 1)` | full | simple (3 columns) | sparse columns; each new type = migration |
| Separate join table per target (`post_comments`, `photo_comments`) | full | `UNION ALL` to see all | most normalized; more tables |
| Supertype table (`commentable(id)`) with every target sharing its PK | full | simple | extra join; subtypes insert into two tables |

Prefer the nullable-FK-with-CHECK when targets are few and stable (<= 5); the supertype when many parts of the system
need "any commentable".

### 9.4 EAV versus JSONB versus wide tables

| Option | Integrity | Query/Index | Storage | Good for | Bad for |
|---|---|---|---|---|---|
| Columns (wide table) | types, NOT NULL, CHECK, FK | full planner statistics, B-tree | tight (NULLs cost a bit in the bitmap) | known, stable attributes | thousands of sparse attributes |
| EAV `(entity_id, attr, value)` | weak (everything is text or a variant) | self-joins per attribute; no stats per attribute | 1 row per fact: 24 B header + 4 B pointer + key + value | user-defined fields with strict per-tenant schemas | any reporting; it reimplements a database badly |
| JSONB | none unless you add `CHECK` on keys | GIN (`jsonb_path_ops`), expression indexes; **no per-key planner statistics**, so selectivity estimates fall back to defaults | values over about 2 KB are TOASTed (compressed, out-of-line); updating one key rewrites the whole value | semi-structured attributes read as a unit; product attribute bags | attributes you filter, join, or aggregate on heavily |
| Hybrid | columns for the core, JSONB for the long tail | promote hot JSONB keys to generated columns | | most catalogs | |

Promotion path: `ALTER TABLE products ADD COLUMN brand text GENERATED ALWAYS AS (attrs->>'brand') STORED;`
then index it. Lab 5 measures the same query over a JSONB key and a real column on 5M rows; expect the planner to
mis-estimate rows for the JSONB predicate (look at estimated versus actual rows in `EXPLAIN ANALYZE`).

### 9.5 Multi-tenancy

| Model | Isolation | Per-tenant ops (restore, move, delete) | Scale limit | Migrations | Noisy neighbor |
|---|---|---|---|---|---|
| Shared tables, `tenant_id` column | logical (needs RLS + composite FKs) | hard: restore one tenant = selective copy | millions of tenants | one migration | high risk; mitigate with quotas and per-tenant rate limits |
| Schema per tenant | namespace-level | moderate (`pg_dump -n`) | thousands: catalog size is `tenants x tables x indexes`; 10,000 tenants x 50 tables x 3 indexes = 2M relations strains catalogs, `pg_dump`, autovacuum, and migration time | N migrations (script and track per schema) | medium |
| Database per tenant | strong | easy (dump/restore, move host) | hundreds per cluster; connection overhead is the limit | N migrations | low |
| Cell-based (tenants pinned to a shard/cell) | strong per cell | per cell | horizontal | per cell, staged | bounded blast radius |

Row-level security enforces tenant isolation in the database:

```sql
ALTER TABLE projects ENABLE ROW LEVEL SECURITY;
ALTER TABLE projects FORCE ROW LEVEL SECURITY;        -- owner is subject to policies too
CREATE POLICY tenant_isolation ON projects
  USING (tenant_id = current_setting('app.tenant_id')::bigint)
  WITH CHECK (tenant_id = current_setting('app.tenant_id')::bigint);
-- per transaction (works with transaction-level pooling):  SET LOCAL app.tenant_id = '42';
```

Facts to be sure of: superusers and roles with `BYPASSRLS` ignore policies; the table owner ignores them unless
`FORCE` is set; with a connection pooler in transaction mode you must use `SET LOCAL` (session-level `SET`
leaks the previous tenant to the next client); policy expressions are added to every query and can defeat
index use if they contain non-leakproof functions, so benchmark. Index every tenant-scoped table with `tenant_id` as the
leading column, and make it part of the PK (or at least of the unique keys) so a shard split by tenant is possible later.

## 10. Financial and inventory patterns

### 10.1 Double-entry ledger

Principles: (1) **append-only**; never update or delete entries, correct with reversing entries. (2) Every
transaction's entries **sum to zero per currency**. (3) Balances are **derived** (sum of entries) with cached
snapshots for speed. (4) Every business operation carries an **idempotency key** so retries do not post twice.

```sql
CREATE TABLE accounts (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  owner_id   bigint, kind text NOT NULL CHECK (kind IN ('asset','liability','equity','revenue','expense')),
  currency   char(3) NOT NULL, UNIQUE (id, currency)
);
CREATE TABLE ledger_transactions (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  idempotency_key text NOT NULL UNIQUE,
  posted_at       timestamptz NOT NULL DEFAULT now(),
  effective_date  date NOT NULL,
  reverses_id     bigint REFERENCES ledger_transactions(id)
);
CREATE TABLE ledger_entries (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  txn_id     bigint NOT NULL REFERENCES ledger_transactions(id),
  account_id bigint NOT NULL, currency char(3) NOT NULL,
  amount_minor bigint NOT NULL CHECK (amount_minor <> 0),   -- signed: debit +, credit -
  FOREIGN KEY (account_id, currency) REFERENCES accounts (id, currency)
);
CREATE INDEX ON ledger_entries (account_id, id);

CREATE FUNCTION assert_balanced() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM ledger_entries WHERE txn_id = NEW.txn_id
             GROUP BY currency HAVING sum(amount_minor) <> 0) THEN
    RAISE EXCEPTION 'transaction % is unbalanced', NEW.txn_id USING ERRCODE = '23514';
  END IF; RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER entries_balanced AFTER INSERT ON ledger_entries
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION assert_balanced();
```

The composite FK `(account_id, currency)` makes it impossible to post a USD entry to a EUR account. The deferred
constraint trigger fires at commit so a transaction can insert its legs one by one. It can be made cheaper by
firing once per transaction (a statement-level approach with transition tables, or a function that inserts all
legs in one statement). A cached `account_balances(account_id, balance_minor, last_entry_id)` is updated in the
same transaction or by a consumer; the invariant is `balance = sum(entries)` and a nightly job proves it.

**Contention.** A single hot account (the platform's "fees" account) becomes a serialization point if balances are
updated in-line. Remedies: do not maintain balance for hot accounts inline (derive by summation up to a
checkpoint plus recent entries), shard the account into sub-accounts, or batch entries.

### 10.2 Inventory and reservations

Three models: **(a)** `stock(sku, on_hand)` decremented at purchase: simple, oversells if the check is separate from
the decrement. Correct form: `UPDATE stock SET on_hand = on_hand - $n WHERE sku = $1 AND on_hand >= $n` then check row count
(or `CHECK (on_hand >= 0)` and handle failure). **(b)** `on_hand` and `reserved` with `CHECK (reserved <= on_hand)`
and a `reservations(id, sku, qty, expires_at, status)` table: supports cart holds with TTL, with a sweeper releasing
expired holds. **(c)** Ledger of stock movements (`+receipt`, `-sale`, `-adjustment`) with derived on-hand: best
audit, slower reads, snapshot for speed. Hot SKUs contend on a single row: for flash sales, shard the stock into `k`
bucket rows and decrement a random bucket, falling back to others when empty. Never trust a cache for the
decrement decision.

### 10.3 Idempotency keys in the schema

Retries are a fact of life (client timeout, queue redelivery). `INSERT INTO payments (...) VALUES (...) ON CONFLICT
(idempotency_key) DO NOTHING RETURNING id;` makes an operation naturally idempotent **if** the key is
scoped correctly: `UNIQUE (merchant_id, idempotency_key)`, not global. Store the original response (or a hash of the
request) so a replay with the same key and a *different* body can be rejected with 422/409. Add `created_at` and a
retention policy (keys older than 24-72 h can be pruned) or the table grows forever. For multi-step operations
persist a `status` (`started`, `completed`, `failed`) so a crash between steps is resumable.

## 11. Worked ERDs

For each: the model, then what it enforces, what it costs, and what was rejected. These seven are the reference
answers for the project and review.

### 11.1 E-commerce marketplace

```mermaid
erDiagram
  USER ||--o{ ADDRESS : has
  USER ||--o{ ORDER : places
  SELLER ||--o{ PRODUCT : lists
  CATEGORY ||--o{ CATEGORY : "parent of"
  CATEGORY ||--o{ PRODUCT : classifies
  PRODUCT ||--|{ VARIANT : "sold as"
  VARIANT ||--o{ STOCK : "stocked in"
  WAREHOUSE ||--o{ STOCK : holds
  ORDER ||--|{ SELLER_ORDER : "split into"
  SELLER ||--o{ SELLER_ORDER : fulfills
  SELLER_ORDER ||--|{ ORDER_ITEM : contains
  VARIANT ||--o{ ORDER_ITEM : "ordered as"
  ORDER ||--o{ PAYMENT : "paid by"
  SELLER_ORDER ||--o{ SHIPMENT : "shipped in"
  USER ||--o{ REVIEW : writes
  PRODUCT ||--o{ REVIEW : receives
  USER {
    bigint id PK
    text email UK
    timestamptz created_at
  }
  ORDER {
    bigint id PK
    bigint user_id FK
    text status
    char currency
    bigint total_minor
    jsonb ship_to "snapshot of address at purchase"
    timestamptz placed_at
  }
  SELLER_ORDER {
    bigint id PK
    bigint order_id FK
    bigint seller_id FK
    text status
  }
  ORDER_ITEM {
    bigint seller_order_id PK, FK
    int line_no PK
    bigint variant_id FK
    int quantity
    bigint unit_price_minor "price paid, snapshot"
  }
  VARIANT {
    bigint id PK
    bigint product_id FK
    text sku UK
    jsonb attrs
  }
  STOCK {
    bigint variant_id PK, FK
    bigint warehouse_id PK, FK
    int on_hand
    int reserved
  }
```

Decisions and why:

* **Order split into `seller_order`.** A marketplace order contains items from several sellers with independent
  fulfillment, shipping and settlement; status is per seller. Rejected: a single `order` with item-level status
  (every seller report needs a filter on items, and "order status" becomes an aggregate with no authority).
* **Price and address are snapshots** (`unit_price_minor`, `ship_to` jsonb). Rejected: FK to `address` and join to
  current price (history rewrites).
* **`variant` is the unit of sale and stock**, `product` the unit of display and review. Rejected: one table with
  nullable size/color columns (explodes combinatorially and duplicates descriptions).
* **`stock(variant_id, warehouse_id)`** separate from `variant` because its write rate (every order) is orders of magnitude above catalog
  writes; isolating it keeps catalog rows and their indexes cold-stable and stops HOT-chain bloat on wide
  variant rows.
* **Categories** via adjacency + closure (read-heavy, rarely moved). Rejected: JSON path string only.
* **Payments** are separate from orders because an order has several attempts (failed card, retry, partial refund). They post to the ledger of 11.4.
* Totals (`order.total_minor`) are denormalized from items for list pages: it is written once in the placing transaction and
  never changed (post-purchase changes are adjustments, new rows).
* Not enforced by the schema: "an order has at least one item" (requires deferred check).

### 11.2 Ride hailing

```mermaid
erDiagram
  RIDER ||--o{ TRIP : requests
  DRIVER ||--o{ TRIP : drives
  DRIVER ||--o{ DRIVER_VEHICLE : operates
  VEHICLE ||--o{ DRIVER_VEHICLE : "operated via"
  TRIP ||--|{ TRIP_EVENT : "state log"
  TRIP ||--o| FARE : "priced as"
  TRIP ||--o{ PAYMENT : "charged by"
  TRIP ||--o{ RATING : "rated in"
  SURGE_ZONE ||--o{ TRIP : "pickup in"
  TRIP {
    bigint id PK "client-generated id makes create idempotent"
    bigint rider_id FK
    bigint driver_id FK "null until matched"
    text status
    bigint pickup_cell "geo cell id"
    bigint dropoff_cell
    timestamptz requested_at
  }
  TRIP_EVENT {
    bigint trip_id PK, FK
    int seq PK
    text event
    timestamptz at
    jsonb data
  }
  DRIVER_VEHICLE {
    bigint driver_id PK, FK
    bigint vehicle_id PK, FK
    tstzrange active_during PK
  }
  FARE {
    bigint trip_id PK, FK
    bigint base_minor
    bigint surge_bps "multiplier in basis points"
    bigint total_minor
  }
```

* **Driver location is not in this schema.** 100,000 online drivers reporting every 4 s is 25,000 updates/s; as
  `UPDATE drivers SET lat, lng` each one writes a new tuple version, a geo index update (a GiST index update is not HOT-eligible when the
  indexed column changes), and WAL, with vacuum falling behind. Keep live positions in an in-memory
  geo-indexed store keyed by cell; persist only sampled breadcrumbs per trip to a partitioned append-only
  table. Rejected: a `location` column on `driver` in the OLTP primary.
* **`driver_vehicle` with `active_during`** and an exclusion constraint (`driver_id WITH =, active_during WITH &&`) so a driver
  is in at most one vehicle at a time, and vehicle ownership is historical.
* **`trip` current status is denormalized** onto the row with the log in `trip_event` (insert-only). The row supports
  "what is happening now"; the log supports disputes, ETA analytics, and state-machine auditing. Updates use compare-and-set
  (`WHERE status = $old`) so two concurrent drivers cannot both accept: `UPDATE trip SET driver_id = $d, status = 'matched' WHERE id = $t AND status = 'requested'`.
* **Geo cell ids** (an H3-like hierarchical grid, stored as `bigint`) beat storing raw latitude/longitude for
  matching because "nearby" becomes an indexed equality/IN on cells rather than a distance scan. PostGIS is the
  alternative when you need true geometry and distance operators.
* Surge multiplier stored as integer **basis points** (15000 = 1.5x), never float.

### 11.3 Social network (follows, posts, likes)

```mermaid
erDiagram
  USER ||--o{ POST : writes
  USER ||--o{ FOLLOW : follows
  USER ||--o{ FOLLOW : "followed by"
  POST ||--o{ LIKE : receives
  USER ||--o{ LIKE : gives
  POST ||--o{ COMMENT : has
  COMMENT ||--o{ COMMENT : "replies to"
  POST ||--|| POST_STATS : "counted in"
  USER {
    bigint id PK
    text handle UK
  }
  FOLLOW {
    bigint follower_id PK, FK
    bigint followee_id PK, FK
    timestamptz created_at
  }
  POST {
    bigint id PK "time-ordered id"
    bigint author_id FK
    text body
    timestamptz created_at
  }
  LIKE {
    bigint post_id PK, FK
    bigint user_id PK, FK
    timestamptz created_at
  }
  POST_STATS {
    bigint post_id PK, FK
    bigint like_count
    bigint comment_count
  }
```

* `FOLLOW` is an associative self-relationship on `USER`. PK `(follower_id, followee_id)` forbids duplicates;
  add `CHECK (follower_id <> followee_id)` and a **second index** `(followee_id, follower_id)` for the reverse
  direction ("who follows me"). Without it, a celebrity's follower list is a full scan.
* `LIKE` PK `(post_id, user_id)` makes "like" idempotent for free (`ON CONFLICT DO NOTHING`).
* **`POST_STATS` is split from `POST`** so that counter churn (one update per like) does not rewrite the wide post row
  (body, media metadata) and does not invalidate its cached copy. This is a physical-design reason for a 1:1 split.
* **Celebrity skew.** With Zipfian follower distribution a few users have millions of followers. The model is fine; the
  access pattern ("build feed for X") is not, and is solved by fan-out choices in later modules. The schema decision here is that `follow`
  must be queryable in both directions and partitionable by either.
* Time-ordered post ids let "latest posts by author" run as an index range scan on `(author_id, id DESC)` with no separate `created_at` sort.
* Rejected: storing `liked_by uuid[]` on post (unbounded row growth, no FK, each like rewrites the row and its TOAST).
* Rejected: cached feed in a table in the same database as source of truth (rebuildable derived data belongs
  in a store you can lose).

### 11.4 Double-entry payments ledger

```mermaid
erDiagram
  ACCOUNT ||--o{ LEDGER_ENTRY : "debited or credited by"
  LEDGER_TRANSACTION ||--|{ LEDGER_ENTRY : balances
  LEDGER_TRANSACTION ||--o| LEDGER_TRANSACTION : reverses
  PAYMENT ||--|| LEDGER_TRANSACTION : "posts as"
  MERCHANT ||--o{ PAYMENT : receives
  MERCHANT ||--o{ IDEMPOTENCY_KEY : scopes
  IDEMPOTENCY_KEY ||--o| PAYMENT : "creates"
  ACCOUNT ||--o| ACCOUNT_BALANCE : "cached as"
  ACCOUNT {
    bigint id PK
    char currency
    text kind
  }
  LEDGER_ENTRY {
    bigint id PK
    bigint txn_id FK
    bigint account_id FK
    bigint amount_minor "signed"
  }
  LEDGER_TRANSACTION {
    bigint id PK
    text idempotency_key UK
    date effective_date
    bigint reverses_id FK
  }
  PAYMENT {
    bigint id PK
    bigint merchant_id FK
    text state
    bigint amount_minor
  }
  IDEMPOTENCY_KEY {
    bigint merchant_id PK, FK
    text key PK
    bytea request_hash
    jsonb response
    timestamptz created_at
  }
  ACCOUNT_BALANCE {
    bigint account_id PK, FK
    bigint balance_minor
    bigint last_entry_id
  }
```

* **Business object versus accounting object.** `payment` is the state machine (authorized, captured, refunded);
  the ledger is the immutable record of money movement. A refund is a new `ledger_transaction` whose `reverses_id`
  points to the original, never an update. Rejected: `payment.amount` mutated on refund (no audit trail).
* **Signed single-column amount** (debit +, credit -) rather than separate `debit` and `credit` columns: the
  balance invariant is `sum(amount_minor) = 0` per transaction and currency, one expression, no sign errors. Rejected: two columns (every
  query must remember `debit - credit`).
* **`ACCOUNT_BALANCE` is a cache.** Updated in the posting transaction with `UPDATE ... SET balance_minor = balance_minor + $d, last_entry_id = $e`;
  a reconciler recomputes from entries. `last_entry_id` lets a read recompute `balance + sum(entries after last_entry_id)` if the cache is behind.
* **Integrity story**: composite FK for currency, deferred balance trigger, `UNIQUE(idempotency_key)`, revoke
  `UPDATE/DELETE` on `ledger_*` from the application role (an immutability guarantee that comes from privileges, not convention).
* Failure to anticipate: external processor says "charged" but your commit failed. The schema's answer is
  an `idempotency_key` stored before calling out, plus a reconciliation job that matches processor reports to ledger transactions by external reference.

### 11.5 Multi-tenant SaaS with RBAC

```mermaid
erDiagram
  TENANT ||--o{ MEMBERSHIP : has
  USER ||--o{ MEMBERSHIP : "belongs via"
  TENANT ||--o{ ROLE : defines
  MEMBERSHIP ||--o{ ROLE_BINDING : granted
  ROLE ||--o{ ROLE_BINDING : "assigned in"
  ROLE ||--o{ ROLE_PERMISSION : includes
  PERMISSION ||--o{ ROLE_PERMISSION : "included in"
  TENANT ||--o{ PROJECT : owns
  PROJECT ||--o{ ROLE_BINDING : "scopes"
  TENANT ||--o{ AUDIT_LOG : records
  TENANT {
    bigint id PK
    text slug UK
    text plan
  }
  USER {
    bigint id PK
    text email UK "global identity"
  }
  MEMBERSHIP {
    bigint id PK
    bigint tenant_id FK
    bigint user_id FK
    text status
  }
  ROLE {
    bigint id PK
    bigint tenant_id FK "null for built-in roles"
    text name
  }
  ROLE_BINDING {
    bigint membership_id FK
    bigint role_id FK
    bigint project_id FK "null = tenant-wide"
  }
  PERMISSION {
    text code PK "e.g. project.write"
  }
  PROJECT {
    bigint id PK
    bigint tenant_id FK
    text name
  }
```

* **`USER` is global, `MEMBERSHIP` is per tenant.** One person can belong to several tenants with different
  roles. Rejected: `user.tenant_id` (forces duplicate identities, breaks SSO across tenants).
* **Permissions are a fixed code-owned set**; **roles are data** (tenant-defined roles allowed). Permission checks
  are `EXISTS` over bindings, cacheable per membership with a version number invalidated on binding changes.
* **Scope on the binding** (`project_id` nullable: tenant-wide when null) gives resource-level RBAC without ACL-per-row explosion.
  Nullable `project_id` in a unique key needs `NULLS NOT DISTINCT` (PG15+) or two partial unique indexes.
* **Composite FKs with `tenant_id`** on every tenant-scoped table, plus RLS, defend against cross-tenant references.
* **Audit log** is partitioned by month and keyed `(tenant_id, at, id)`; it is write-heavy and read by
  tenant, so tenant-first ordering lets a tenant export be a contiguous range.
* Hierarchy of teams/orgs inside a tenant: adjacency + `ltree` if permission inheritance down the tree is needed.
  Rejected: ABAC policy engine in SQL for the first version (flexible, but unindexable and hard to audit).

### 11.6 Booking and reservations with double-booking prevention

```mermaid
erDiagram
  PROPERTY ||--|{ ROOM : contains
  ROOM ||--o{ BOOKING : "reserved by"
  GUEST ||--o{ BOOKING : makes
  ROOM ||--o{ RATE : "priced by"
  BOOKING ||--o{ BOOKING_HOLD : "temporarily held as"
  BOOKING ||--o{ PAYMENT : "paid via"
  ROOM {
    bigint id PK
    bigint property_id FK
    text room_type
  }
  BOOKING {
    bigint id PK
    bigint room_id FK
    bigint guest_id FK
    tstzrange during "exclude overlap where active"
    text status
    timestamptz hold_expires_at
  }
  RATE {
    bigint room_id FK
    daterange valid "exclude overlap per room"
    bigint nightly_minor
  }
```

Two valid designs for "never double book":

| Design | Mechanism | Strengths | Weaknesses |
|---|---|---|---|
| Range + exclusion constraint | `EXCLUDE USING gist (room_id WITH =, during WITH &&) WHERE (status IN ('held','confirmed'))` | one row per booking; arbitrary granularity (hourly, nightly); atomic | PostgreSQL-specific; GiST index write cost; inventory-by-room-type (any room of type X) needs more logic |
| Night inventory rows | `room_night(room_id, night, booking_id)`, `UNIQUE (room_id, night)`; a 3-night booking inserts 3 rows | portable; trivial to count availability by type and date with `GROUP BY`; supports `quantity` per type | N rows per booking; partial failure inside the multi-row insert is handled by the transaction; fixed granularity |

Other approaches and their failure modes: `SELECT ... FOR UPDATE` on the room row serializes all bookings of a room
(correct, but a hot room becomes a queue); `SERIALIZABLE` isolation catches the anomaly but needs retry loops for
`40001` failures; a plain `SELECT` check then `INSERT` under `READ COMMITTED` is **incorrect** (Lab 6 reproduces it with
two sessions). Holds: insert with `status = 'held'` and `hold_expires_at`; a sweeper updates expired holds to
`cancelled` (or the exclusion `WHERE` clause includes `hold_expires_at > now()`, which is **not allowed**: index predicates must be immutable, so you need the sweeper).
Rates are effective-dated with a per-room exclusion constraint so the price for a night is a unique lookup.

### 11.7 Time-series / IoT

```mermaid
erDiagram
  DEVICE_TYPE ||--o{ DEVICE : classifies
  DEVICE ||--o{ SENSOR : "has"
  SENSOR ||--o{ READING : produces
  SENSOR ||--o{ READING_ROLLUP : "summarized as"
  DEVICE ||--o{ DEVICE_STATE_CHANGE : logs
  DEVICE {
    bigint id PK
    bigint device_type_id FK
    text serial UK
    timestamptz provisioned_at
  }
  SENSOR {
    int id PK
    bigint device_id FK
    text metric
    text unit
  }
  READING {
    bigint sensor_id PK, FK
    timestamptz ts PK "event time"
    double value
    timestamptz ingested_at "processing time"
  }
  READING_ROLLUP {
    bigint sensor_id PK, FK
    timestamptz bucket PK "1 minute or 1 hour"
    double min
    double max
    double avg
    bigint n
  }
```

* **Narrow versus wide.** One row per reading (narrow) is flexible (new metric = new sensor row) and costs about 24 B header + 4 B pointer +
  `sensor_id` 8 + `ts` 8 + `value` 8 + `ingested_at` 8 ~ 60 B plus about 30 B of index per row. Wide (one row per device
  timestamp, a column per metric) amortizes the header: for 5 metrics about 24 + 4 + 8 + 8 + 40 = 84 B, i.e. 17 B/metric versus 60-90 B/metric. At 100,000 devices x 5
  metrics every 10 s (50,000 readings/s) narrow is about 3 MB/s heap, about 260 GB/day before indexes and WAL; wide is about 0.85 MB/s, about 70 GB/day. (Approximate; compute for your own row layout.)
  Rejected: JSONB per reading (largest and slowest to aggregate).
* **Partition by time** (`PARTITION BY RANGE (ts)`, daily or weekly) so retention is `DROP`/`DETACH` of a partition
  (instant, no vacuum) instead of a multi-hour `DELETE` that bloats the table. The PK must include the partition key
  (`(sensor_id, ts)` satisfies this). Keep partition count in the low hundreds; thousands of partitions slow planning.
* **Index** on a time-ordered append-only table: a **BRIN** index on `ts` is orders of magnitude smaller than B-tree
  (kilobytes versus gigabytes) and effective when physical order correlates with time; keep a B-tree on `(sensor_id, ts)` for per-sensor queries.
* **Late and out-of-order data**: `ts` is event time; `ingested_at` is processing time. Rollups must be
  recomputable for a window (`INSERT ... ON CONFLICT (sensor_id, bucket) DO UPDATE`), with a watermark after which buckets are final.
* **Rollups** at 1 min and 1 hour make dashboards read thousands of rows rather than millions; raw data expires
  after e.g. 14 days, minute rollups after 90 days, hourly kept for years. TimescaleDB packages hypertables and continuous aggregates over Postgres; the design above is what it automates.
* Duplicates from at-least-once ingestion are absorbed by the PK `(sensor_id, ts)` with `ON CONFLICT DO NOTHING`.

## 12. Schema evolution without downtime

### 12.1 What takes locks (Postgres 16)

| Operation | Lock / behavior | Safe pattern |
|---|---|---|
| `ADD COLUMN` nullable, or with a constant (non-volatile) `DEFAULT` | brief `ACCESS EXCLUSIVE`, metadata-only since PG11 | direct |
| `ADD COLUMN ... DEFAULT random()` or other volatile default | full table rewrite under `ACCESS EXCLUSIVE` | add nullable, backfill in batches |
| `ALTER COLUMN TYPE` | usually rewrite (some binary-compatible changes are exempt, e.g. widening `varchar(n)` limit) | new column, dual write, backfill, swap |
| `SET NOT NULL` | full scan under `ACCESS EXCLUSIVE` | add `CHECK (col IS NOT NULL) NOT VALID`, `VALIDATE CONSTRAINT`, then `SET NOT NULL` (PG12+ uses the validated check to skip the scan), drop the check |
| `ADD FOREIGN KEY` | scans and locks both tables (`SHARE ROW EXCLUSIVE`) | `ADD ... NOT VALID`, then `VALIDATE CONSTRAINT` (only `SHARE UPDATE EXCLUSIVE`, concurrent with reads and writes) |
| `CREATE INDEX` | blocks writes for the build | `CREATE INDEX CONCURRENTLY` (two scans, cannot run in a transaction; failure leaves an `INVALID` index to drop) |
| `DROP COLUMN` | metadata-only, space reclaimed lazily | after code no longer reads/writes it |
| `RENAME` | instant but breaks running code | never rename in place; expand/contract |

The hidden killer is **lock queueing**: an `ALTER TABLE` waiting for `ACCESS EXCLUSIVE` behind a long-running
transaction blocks every later query on the table, even plain `SELECT`s, because they queue behind the waiting
ALTER. A 2 ms migration plus a 30 s idle-in-transaction session equals a 30 s outage. Always set
`SET lock_timeout = '2s'` for DDL and retry with backoff; set `statement_timeout` too, and watch `pg_stat_activity` for long
transactions first.

### 12.2 Expand / migrate / contract

```mermaid
sequenceDiagram
  participant S as Schema
  participant A as App versions
  Note over S,A: Phase 1 expand
  S->>S: add nullable new column / table / index concurrently
  Note over S,A: Phase 2 dual write
  A->>S: deploy v2 writes old and new
  Note over S,A: Phase 3 backfill
  S->>S: batch update old rows (PK ranges, small transactions)
  Note over S,A: Phase 4 switch reads
  A->>S: deploy v3 reads new, still writes both
  Note over S,A: Phase 5 contract
  A->>S: deploy v4 stops writing old
  S->>S: drop old column / constraint
```

Invariant: **every schema state must work with the application version before and after.** That is why steps
are sequenced as separate deploys. Backfill rules: batch by primary-key range (`WHERE id BETWEEN $a AND $b`), 1,000 to 10,000
rows per transaction, sleep between batches proportional to replication lag, make it idempotent and resumable (store the high-water
mark), and measure vacuum and WAL impact. A single `UPDATE t SET new = old` over 500M rows creates 500M dead tuples
(table doubles in size), one huge transaction, and replica lag measured in hours.

```rust
/// Expand/contract as an explicit state machine. Each step must be
/// compatible with BOTH the previous and the next application version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Start,
    Expanded,      // new nullable column exists; old code ignores it
    DualWrite,     // app v2 writes old+new
    Backfilled,    // all old rows copied in batches
    ReadNew,       // app v3 reads new column
    StopWriteOld,  // app v4 writes only new
    Contracted,    // old column dropped
}

impl Phase {
    fn next(self, backfill_remaining: u64) -> Result<Phase, &'static str> {
        use Phase::*;
        Ok(match self {
            Start => Expanded,
            Expanded => DualWrite,
            DualWrite => Backfilled,
            Backfilled if backfill_remaining > 0 => return Err("backfill incomplete"),
            Backfilled => ReadNew,
            ReadNew => StopWriteOld,
            StopWriteOld => Contracted,
            Contracted => return Err("done"),
        })
    }
}

fn main() {
    let mut p = Phase::Start;
    let mut remaining = 3_u64;
    loop {
        // Backfill runs in batches; the guard blocks ReadNew until it is zero.
        match p.next(remaining) {
            Ok(n) => { println!("{p:?} -> {n:?}"); p = n; }
            Err("done") => break,
            Err(e) => { println!("{p:?} blocked: {e}"); remaining = 0; }
        }
    }
    assert_eq!(p, Phase::Contracted);
}
```

The guard on `Backfilled -> ReadNew` is the point: moving reads before the backfill completes returns NULLs for
old rows. Real tooling (gh-ost, pg-osc, pgroll) automates parts of this; the principle is
unchanged. Rollback is possible until the contract step; after dropping the old column the only rollback is a restore, so delay contraction
until the new path has run through a full business cycle.

Lab 9 runs this on a live table under write traffic and measures p99 write latency and lock waits per phase.

## 13. OLTP versus OLAP modeling

| Aspect | OLTP | OLAP |
|---|---|---|
| Workload | many small point reads and writes | few large scans and aggregations |
| Model | normalized (3NF/BCNF) | star/snowflake, denormalized |
| Storage | row store | column store (compression, vectorized scans) |
| Indexes | many, selective | few; partitions and sort keys |
| Consistency | strict constraints | loaded in batches, constraints checked in the pipeline |
| Keys | surrogate PKs with FKs | surrogate dimension keys; facts reference them |

**Star schema** (Kimball): a **fact** table at a declared grain ("one row per order line") with foreign keys
to **dimension** tables (`dim_date`, `dim_product`, `dim_customer`, `dim_seller`) and numeric **measures**
(`quantity`, `revenue_minor`). Measures are additive, semi-additive (balances: not additive over time) or
non-additive (ratios: store numerator and denominator). **Declare the grain first**; mixing grains in one fact
table is the most common error. **Snowflake** normalizes dimensions further (saves little space, adds joins; prefer
star unless a dimension is huge and shared).

**Slowly changing dimensions** (a customer changes country): Type 0 retain original; **Type 1** overwrite (loses
history, past facts re-attribute); **Type 2** add a row per version (`valid_from, valid_to, is_current`, new surrogate
key; facts keep pointing at the version that was true at the time, so history is correct); **Type 3** add a
"previous value" column (one level of history); Type 6 combines 1+2+3. Type 2 is the default for attributes where history matters.

```sql
CREATE TABLE dim_customer (
  customer_sk  bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  customer_id  bigint NOT NULL,            -- natural/business key
  country      char(2) NOT NULL,
  plan         text NOT NULL,
  valid_from   timestamptz NOT NULL,
  valid_to     timestamptz NOT NULL DEFAULT 'infinity',
  is_current   boolean NOT NULL DEFAULT true
);
CREATE UNIQUE INDEX ON dim_customer (customer_id) WHERE is_current;
```

ELT pipeline from OLTP: CDC or nightly extract into staging, then load facts by joining to `dim_*` on
`customer_id AND event_time >= valid_from AND event_time < valid_to` to pick the right version. Late-arriving facts
and "unknown member" placeholder dimension rows (`customer_sk = -1`) are the parts people forget.

## 14. Modeling for access patterns: document and key-value stores

Relational design starts from the data and asks queries later; key-value/wide-column/document design starts from
the **queries** and derives the data. In DynamoDB-style single-table design the partition key selects the storage
partition and the sort key orders items within it, so one `Query` retrieves a whole "aggregate" in a single request:

| PK | SK | attributes |
|---|---|---|
| `USER#42` | `PROFILE` | name, email |
| `USER#42` | `ORDER#2026-01-05#9001` | status, total_minor |
| `USER#42` | `ORDER#2026-01-05#9001#ITEM#1` | sku, qty |
| `ORDER#9001` | `META` | user_id, status (duplicate for lookup by order id) |

Query "user 42 with recent orders" = `PK = USER#42 AND SK BEGINS_WITH ORDER#`. Properties that are true and drive
the trade-offs: items are accessed by key or key range only; an item is limited to 400 KB; secondary access
patterns need a Global Secondary Index (eventually consistent, extra write cost) or duplicated items; there are no
joins and no ad-hoc queries; a hot partition key throttles, so high-cardinality keys (or write sharding with a
suffix `#0..N`) are mandatory; transactions are limited in size and scope.

| Dimension | Relational (normalized) | Single-table KV/document |
|---|---|---|
| New query pattern | add index or write SQL | often a data migration and new GSI |
| Joins and aggregates | native | application-side or precomputed |
| Predictable latency at huge scale | needs sharding effort | designed-in |
| Integrity (FK, CHECK, uniqueness across items) | declarative | application or conditional writes |
| Ad-hoc analytics | easy | export to a warehouse |
| Cost of getting the model wrong | index changes | re-keying data |

Document stores (MongoDB): embed when the child is owned by the parent, bounded in size and read with it
(order lines in an order; the 16 MB document limit and unbounded-array growth are the failure modes); reference when
the child is shared, unbounded or independently queried. The rule of thumb that transfers from relational: **model the
aggregate boundary around the transaction boundary**. The review's drill compares one marketplace read path in SQL and in
single-table form.

## 15. Failure modes: how they present

| Symptom | Metric / evidence | Root cause | Mitigation |
|---|---|---|---|
| Insert latency creeps up as the table grows; WAL rate high | `pg_stat_wal`, `wal_fpi` high; cache misses on index; `pg_relation_size` of PK ~1.8x expected | random UUIDv4 PK | UUIDv7/bigint; bigger `shared_buffers`; `wal_compression` |
| p99 write latency spikes during deploy | lock waits in `pg_stat_activity`, `wait_event = relation` | DDL queued behind a long transaction | `lock_timeout`, retry, kill idle-in-transaction |
| Row count of a "unique" thing > 1 | duplicate natural key | surrogate PK without UNIQUE on business key | add partial unique index after dedupe |
| `INSERT` fails randomly in prod only | `23505` at peak concurrency | check-then-insert race | constraint plus conflict handling |
| Slow list page after a join was added | seq scan on child; `Rows Removed by Filter` huge | FK column not indexed | index every FK you query by |
| Table 3x larger than live data | `n_dead_tup`, `pgstattuple` | high-churn column updates (counters, status, location) in a wide table | split hot columns; tune fillfactor and autovacuum; HOT updates |
| Estimated rows wildly off | `EXPLAIN ANALYZE` estimate vs actual differ 100x | JSONB predicate or correlated columns without extended statistics | generated column + index; `CREATE STATISTICS` |
| Replica lag after a backfill | `pg_stat_replication.replay_lag` hours | one giant transaction | batched backfill with throttle |
| Cross-tenant data visible | audit shows tenant A rows in tenant B response | missing `tenant_id` predicate, no RLS, session variable leaked across pooled connections | RLS, `SET LOCAL`, composite FKs |
| Balances disagree with entries | reconciliation job nonzero | entries updated or deleted; cache updated outside txn | revoke UPDATE/DELETE; recompute; alert |
| Consumers miss rows | rows with lower ids appear later | polling on sequence id | logical decoding or outbox fence |
| Disk full from "delete old data" | DELETE of 1B rows bloats | no partitioning | partition by time, drop partitions |

## 16. Labs, project, and how this module is exercised

Labs (details in `labs.md`; all on the `postgres.yml` stack, data from `sdm gen`, explicit seeds):

| Lab | Topic | Core measurement |
|---|---|---|
| 1 | Build the marketplace schema; load users, products, orders, items (millions of rows) with `sdm gen` and `COPY` | load time, table and index sizes, `pg_total_relation_size` |
| 2 | Normalized vs denormalized: order-history page, seller revenue, top products; counter hot row | `EXPLAIN (ANALYZE, BUFFERS)` buffers and time, update throughput on one row |
| 3 | bigint vs UUIDv4 vs UUIDv7 keys: insert throughput, index size, WAL bytes | rows/s, `pg_relation_size`, `pg_stat_wal` delta |
| 4 | Closure table vs adjacency CTE on a 1M-node tree | subtree query latency, storage, move-subtree cost |
| 5 | JSONB vs columns | plan estimates vs actuals, index size, update cost |
| 6 | Double booking under concurrent sessions: naive check, `FOR UPDATE`, exclusion constraint, serializable | conflicts and violations per approach |
| 7 | Expand/contract on a live table under write load; plus the naive migration for contrast | p99 write latency, lock waits, replica lag per phase |
| 8 | Multi-tenancy: shared table with RLS vs schema-per-tenant (catalog growth) | planner overhead, catalog size, migration time |

Project (`project.md`): end-to-end marketplace: requirements, conceptual and logical ERD, physical DDL,
access-pattern table, index plan, load of 10M+ orders, benchmark of 12 specified queries against SLOs, a written
review of at least 6 decisions and a migration plan for 3 requirement changes. `drills.md` has sizing and
reasoning exercises (row size, index size, partition counts, lock analysis). `review.md` has self-check questions and
interview prompts (design a ledger; design a booking system; justify a denormalization).

## 17. Day-by-day plan (7 days, 1.5-3 h each)

| Day | Focus | Read | Do |
|---|---|---|---|
| 1 | Modeling process, ERDs, normalization | sections 2-4 | `drills.md` set A (FD closure, decomposition by hand, lossless and preservation checks); redraw the 3.2 ERD from memory; Lab 1 (schema and data load) |
| 2 | Denormalization, keys, constraints | sections 5-7 | Lab 2 and Lab 3; record numbers in a table against section 6.2 estimates |
| 3 | Money, time, history, state, hierarchies, M:N, polymorphism, JSONB | sections 8-9 | Lab 4 and Lab 5; `drills.md` set B (row size estimation, tree sizing) |
| 4 | Multi-tenancy, ledger, inventory, idempotency | sections 9.5, 10 | Lab 6, Lab 7 and Lab 8; sketch the ledger posting path |
| 5 | The seven reference ERDs | section 11 | Redraw three from memory, then critique them: what was missed? `drills.md` set C |
| 6 | Evolution, OLAP, access-pattern modeling | sections 12-14 | Lab 9 and Lab 10; write the star schema for the marketplace |
| 7 | Project start, review | `project.md`, section 15 | Project milestones 1-3 (requirements to physical DDL); `review.md` questions |

The project needs about 2-3 further sessions: load and benchmark, trade-off review, migration plan.

## 18. Anti-patterns and interview traps

* **"Add `deleted_at` everywhere."** Every query, unique key and FK pays for it. Decide per entity.
* **EAV for "flexibility."** You get flexibility of schema and lose integrity, statistics, indexing and readability.
* **Premature denormalization.** The first answer to a slow join is the right index, not a copy of the column.
* **Premature normalization of snapshots.** Price paid, address shipped to and tax rate applied are facts, not references.
* **Float money, naive timestamps, `varchar(255)` by habit.**
* **UUID primary key chosen "for scale"** with no mention of index locality, or bigint chosen with no mention of enumeration and merge across shards. Trap: answer with the measured trade-off, not a slogan.
* **A status column with free text** and no transition rules; two booleans (`is_paid`, `is_shipped`) encoding an implicit state machine with 4 states, 2 of them illegal.
* **God table** `entities(type, data jsonb)` justified as "schemaless."
* **Polymorphic FK without constraint** and no orphan check.
* **Counting with `SELECT count(*)` on every page** over a table of 100M rows (it is a scan under MVCC).
* **One migration to rule them all**: rename a column in one deploy.
* **No index on FK columns** (Postgres does not create them).
* **Treating "microservices own their data" as a reason to skip constraints**: the invariants still exist; you have moved them to application code and sagas.
* **Interview trap: jumping to sharding.** A single well-modeled Postgres primary handles on the order of
  thousands to tens of thousands of simple transactions per second on modest hardware. Quantify the load before partitioning data across machines; model first, shard last.
* **Interview trap: "just use NoSQL because it scales."** Name the access patterns; if you cannot, you cannot model for a key-value store.
* **Interview trap: normalizing on sample data.** FDs come from the domain, not from the rows you happen to see.

## 19. Further reading

* Martin Kleppmann, *Designing Data-Intensive Applications* (2017), chapters 2 (data models and query languages), 3 (storage and retrieval), 7 (transactions).
* C. J. Date, *An Introduction to Database Systems* (multiple editions): the formal treatment of FDs, normal forms, and the relational model.
* E. F. Codd, "A Relational Model of Data for Large Shared Data Banks," *CACM* (1970).
* Peter Chen, "The Entity-Relationship Model: Toward a Unified View of Data," *ACM TODS* (1976).
* Philip A. Bernstein, "Synthesizing Third Normal Form Relations from Functional Dependencies," *ACM TODS* (1976).
* Ronald Fagin, "Multivalued Dependencies and a New Normal Form for Relational Databases," *ACM TODS* (1977).
* Bill Karwin, *SQL Antipatterns* (2010): polymorphic associations, EAV, naive trees, and more.
* Joe Celko, *Trees and Hierarchies in SQL for Smarties* (2nd ed. 2012).
* Ralph Kimball and Margy Ross, *The Data Warehouse Toolkit* (3rd ed., 2013): star schemas and slowly changing dimensions.
* Richard Snodgrass, *Developing Time-Oriented Database Applications in SQL* (1999).
* David Hay, *Data Model Patterns: Conventions of Thought* (1996).
* Markus Winand, *SQL Performance Explained* (2012): index design and execution.
* Scott Ambler and Pramod Sadalage, *Refactoring Databases: Evolutionary Database Design* (2006).
* Alex DeBrie, *The DynamoDB Book* (2020): single-table design.
* Pat Helland, "Life beyond Distributed Transactions: an Apostate's Opinion" (CIDR 2007) and "Immutability Changes Everything" (CIDR 2015): aggregates, idempotence, and append-only data.
* Giuseppe DeCandia et al., "Dynamo: Amazon's Highly Available Key-value Store" (SOSP 2007).
* Henry Garcia-Molina, Jeffrey Ullman, Jennifer Widom, *Database Systems: The Complete Book*: normalization chapters.
* RFC 9562, "Universally Unique IDentifiers (UUIDs)" (2024).
* PostgreSQL 16 documentation: "Constraints," "Range Types," "Row Security Policies," "Explicit Locking," "ALTER TABLE," "Index Types," "Table Partitioning," "Routine Vacuuming."
