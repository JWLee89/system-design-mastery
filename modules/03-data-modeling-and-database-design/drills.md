# Module 03 drills: Data modeling and database design

Sixteen paper-and-pencil drills. No database is required (a few answers include SQL you can paste into the lab Postgres to see it work). Work each one with the answer folded, write your result down, then compare. If you disagree with an answer, recompute before concluding anything: every number below was computed twice.

Conventions used in the arithmetic (all from lesson sections 4, 6.3 and 9; PostgreSQL 16, 8 KiB pages):

* Heap tuple: 24-byte header (23 bytes plus padding to 8), data aligned per column type (`bigint`/`timestamptz` 8, `int` 4, `boolean` 1, short `text` 1-byte header and no alignment), whole tuple rounded up to a multiple of 8, plus a 4-byte line pointer. A page offers 8,168 bytes after its 24-byte header.
* B-tree entry: 8-byte index tuple header, key data, rounded up to a multiple of 8, plus a 4-byte line pointer. Leaf pages are 90 percent full for an index built by `CREATE INDEX`; random inserts settle near 70 percent.
* Decimal units: 1 GB = 10^9 bytes (the lesson tables use the same).

Index of drills: 1 to 5 normalization; 6 and 7 ERD from requirements; 8 key choice; 9 to 12 size and planner arithmetic; 13 and 14 denormalization; 15 hierarchies; 16 migration ordering.

---

## Drill 1: Candidate keys and BCNF on a cycle of dependencies

`R(a, b, c, d)` with functional dependencies `a -> b`, `b -> c`, `c -> a`.

1. Compute `a+`, `b+`, `c+`, `d+` and list all candidate keys.
2. Which attributes are prime? Is `R` in 3NF? In BCNF?
3. Decompose to BCNF. Check losslessness and dependency preservation.

<details><summary>Answer</summary>

1. `a+ = {a, b, c}` (a gives b, b gives c). `b+ = {a, b, c}` (b gives c, c gives a). `c+ = {a, b, c}`. `d+ = {d}`. No FD has `d` on a right-hand side, so `d` is in every key. Try `{a, d}`: `{a,d}+ = {a, b, c, d}` = all. By symmetry `{b, d}` and `{c, d}` are keys too. None of the three is a subset of another. **Candidate keys: `{a,d}`, `{b,d}`, `{c,d}`.** (Check that no single attribute is a key: all four closures above are proper subsets.)
2. Prime attributes are those in at least one candidate key: `a`, `b`, `c`, `d` (all four). 3NF requires, for every FD `X -> A`, that `X` is a superkey or `A` is prime. Every right-hand side is prime, so **`R` is in 3NF**. `a -> b` has left side `a`, whose closure `{a,b,c}` is not all of `R`, so `a` is not a superkey: **not in BCNF** (same for `b -> c` and `c -> a`).
3. Split on `a -> b` using the closure of `a`: `R1(a, b, c)` (the closure) and `R2(a, d)` (the left side plus the rest). Lossless: `R1 ∩ R2 = {a}` and `a -> {a,b,c}` holds, so `{a}` is a key of `R1`. In `R1`, the FDs are `a -> b`, `b -> c`, `c -> a`, and each left side is a key of `R1` (each closes to `{a,b,c}`): BCNF. `R2(a, d)` has only trivial FDs, key `{a,d}`: BCNF. All three original FDs live inside `R1`: dependencies preserved. Result: `R1(a,b,c)` with three candidate keys, `R2(a,d)`.

Why it matters: the original design repeats the (a,b,c) triple once per `d`, an update anomaly. Recompute check: 4 attributes, 3 two-element keys, 3 FDs, 2 result tables.
</details>

---

## Drill 2: BCNF decomposition with a chain

`Enroll(s, c, i, r, g)`: student `s`, course `c`, instructor `i`, instructor's office room `r`, grade `g`. FDs: `{s,c} -> g`, `c -> i`, `i -> r`.

1. State the candidate key(s) and show the closure computation.
2. Name every FD that violates 2NF, 3NF and BCNF.
3. Decompose to BCNF, give the final tables with keys, and check lossless join and dependency preservation.

<details><summary>Answer</summary>

1. Neither `s` nor `c` appears on any right-hand side, so both must be in every key. `{s,c}+`: start `{s,c}`; `{s,c} -> g` adds `g`; `c -> i` adds `i`; `i -> r` adds `r`: `{s,c,g,i,r}` = all five. **Candidate key: `{s,c}` only** (any key must contain both `s` and `c`, so it is minimal and unique).
2. 2NF (no non-prime attribute depends on part of the key): `c -> i` violates it (`i` depends on part of the key `c`), and `r` depends on `c` through `i`. 3NF: `i -> r` violates (`i` is not a superkey, `r` is not prime); `c -> i` also violates 3NF (`c` is not a superkey, `i` not prime). BCNF: `c -> i` and `i -> r` both (neither `c` nor `i` is a superkey).
3. Split on `i -> r`: `Instructor(i, r)` and `R'(s, c, i, g)`. In `R'` the violation is `c -> i`: split `Course(c, i)` and `Enroll(s, c, g)`. Final:
   * `Instructor(i, r)`, key `i`
   * `Course(c, i)`, key `c`, `i` references `Instructor`
   * `Enroll(s, c, g)`, key `{s,c}`, `c` references `Course`
   Lossless: first split shares `{i}`, which is the key of `Instructor` (so it determines all of its side); the second shares `{c}`, the key of `Course`. Preservation: `i -> r` in `Instructor`, `c -> i` in `Course`, `{s,c} -> g` in `Enroll`: all three are single-table keys. Each table is in BCNF because every non-trivial FD there has a key on the left.

Recompute check: 3 tables, 5 attributes distributed 2 + 2 + 3 = 7 (the shared attributes `i` and `c` appear twice, which is exactly the two foreign keys).
</details>

---

## Drill 3: In 3NF but not BCNF, and the composite foreign key trick

`Tutoring(student, subject, teacher)`. Rules: a student has one teacher per subject (`{student, subject} -> teacher`); each teacher teaches exactly one subject (`teacher -> subject`).

1. Find all candidate keys. Is the table in 3NF? BCNF?
2. Show the BCNF decomposition and why it loses a dependency (give a concrete bad row set).
3. Keep the single table but enforce both rules in PostgreSQL without a trigger.

<details><summary>Answer</summary>

1. `{student, subject}+ = {student, subject, teacher}`: key. `{student, teacher}+`: `teacher -> subject` adds `subject`: all attributes, key. Single attributes do not work (`student+ = {student}`, `subject+ = {subject}`, `teacher+ = {teacher, subject}`). **Candidate keys: `{student, subject}` and `{student, teacher}`.** All three attributes are prime. 3NF: yes (every right-hand side is prime). BCNF: no, because `teacher -> subject` has the non-superkey `teacher` on the left.
2. Decompose on `teacher -> subject`: `TeacherSubject(teacher, subject)` (key `teacher`) and `StudentTeacher(student, teacher)` (key both). Lossless (`teacher` is a key of `TeacherSubject`). But `{student, subject} -> teacher` needs `student`, `subject` and `teacher` together and is in neither table, so no single-table constraint enforces it. Bad data the schema now accepts: `TeacherSubject = {(t1, math), (t2, math)}` and `StudentTeacher = {(ann, t1), (ann, t2)}`: Ann has two math teachers, which the business rule forbids, and joining the tables shows it only after the fact.
3. Keep `Tutoring` as is and make the rule `teacher -> subject` a foreign key to a reference table:

```sql
CREATE TABLE teacher_subject (
  teacher text PRIMARY KEY,
  subject text NOT NULL,
  UNIQUE (teacher, subject));                       -- the FK target must be unique
CREATE TABLE tutoring (
  student text NOT NULL,
  subject text NOT NULL,
  teacher text NOT NULL,
  PRIMARY KEY (student, subject),                   -- enforces {student, subject} -> teacher
  FOREIGN KEY (teacher, subject) REFERENCES teacher_subject (teacher, subject));  -- enforces teacher -> subject
```

The redundancy (the subject repeated per row) remains but can no longer disagree with `teacher_subject`. This is why practitioners target 3NF and accept a BCNF violation when the lost dependency matters (lesson 4.4).
</details>

---

## Drill 4: Synthesis versus naive splitting

`R(a, b, c, d, e)` with FDs `a -> b`, `{b,c} -> d`, `d -> e`.

1. Candidate key(s).
2. Decompose by repeatedly splitting on the first violating FD in the order `a -> b`, then `d -> e`. Which original FD is lost?
3. Produce a decomposition with the 3NF synthesis method (one relation per FD of a minimal cover, plus a key relation if no relation contains a key). Check normal forms, losslessness and preservation.

<details><summary>Answer</summary>

1. `a` and `c` appear on no right-hand side, so both are in every key. `{a,c}+`: `a -> b` adds `b`; `{b,c} -> d` adds `d`; `d -> e` adds `e`: all five. **Candidate key: `{a,c}`.**
2. Split on `a -> b`: `R1(a, b)` and `R2(a, c, d, e)`. FDs that survive in `R2` (projection of the closure on `{a,c,d,e}`): `{a,c} -> d` (via `a -> b`, then `bc -> d`), `{a,c} -> e`, `d -> e`. Key of `R2` is `{a,c}`. `d -> e` violates BCNF: split `R3(d, e)` and `R4(a, c, d)`. Final: `R1(a,b)`, `R3(d,e)`, `R4(a,c,d)`. All BCNF and lossless, but test preservation: the union of the projected FDs is `a -> b`, `{a,c} -> d`, `d -> e`. Closure of `{b,c}` under those: `{b,c}` only. So **`{b,c} -> d` is lost**: no table contains `b`, `c` and `d` together, and two rows could agree on `b` and `c` yet disagree on `d` without any constraint noticing.
3. Minimal cover: the given FDs already are (single attributes on the right, no redundant left attributes, none redundant). One relation per FD: `S1(a, b)`, `S2(b, c, d)`, `S3(d, e)`. Does any contain the key `{a,c}`? No, so add `S4(a, c)`. Check: `S1` key `a`; `S2` key `{b,c}`; `S3` key `d`; `S4` key `{a,c}` (all attributes). Every non-trivial FD has a key on the left: **BCNF**, and all three FDs are enforced by single-table keys: **preserved**. Lossless: guaranteed by the key relation `S4` (the synthesis theorem); verify by joining `S4 ⋈ S1` (on `a`, `a` is the key of `S1`), then `⋈ S2` (on `{b,c}`, a key of `S2`), then `⋈ S3` (on `d`, key of `S3`): each join adds attributes determined by the shared ones, so no spurious rows.

Lesson: the order of splits matters; when preservation matters, synthesize or choose the splitting order that keeps each FD inside one relation. Recompute check: 5 attributes; naive result 3 tables (2 + 2 + 3 attributes); synthesis result 4 tables (2 + 3 + 2 + 2).
</details>

---

## Drill 5: A lossy decomposition, with data

`R(a, b, c)` has one FD, `a -> b`. Rows: `(1, x, p)`, `(2, x, q)`.

1. A colleague decomposes `R` into `S(a, b)` and `T(b, c)`. Compute the natural join and say what is wrong.
2. State the lossless-join test and apply it.
3. Give a lossless decomposition.

<details><summary>Answer</summary>

1. `S = {(1,x), (2,x)}`, `T = {(x,p), (x,q)}`. Join on `b = x`: `(1,x,p)`, `(1,x,q)`, `(2,x,p)`, `(2,x,q)`: four rows from two. `(1,x,q)` and `(2,x,p)` are spurious: the decomposition is lossy (information about which `c` goes with which `a` is gone).
2. For a binary decomposition into `R1` and `R2`, it is lossless iff `R1 ∩ R2 -> R1` or `R1 ∩ R2 -> R2` holds. Here `S ∩ T = {b}`. Does `b -> {a,b}` hold? No (`b` is `x` for both `a = 1` and `a = 2`). Does `b -> {b,c}`? No. Neither: lossy.
3. Split along the FD instead: `S(a, b)` and `U(a, c)`. `S ∩ U = {a}` and `a -> b` holds, so `a` determines all of `S`: lossless. Join: `(1,x,p)`, `(2,x,q)`: exactly the original two rows.

Recompute check: 2 rows in, 2 x 2 = 4 rows out of the bad join, 2 spurious.
</details>

---

## Drill 6: ERD from requirements (library lending)

Requirements:

* The library owns titles (a work, with an optional ISBN-13) and physical copies of titles (each copy has a unique barcode).
* Members have a unique card number.
* A member can borrow a copy; a loan records when it was taken, when it is due and when it was returned. A copy can be on at most one open loan at a time. History is kept.
* A member can reserve a title (not a specific copy). A member can have at most one open (unfulfilled) reservation per title.
* Titles can have several copies; a title may have zero copies temporarily.

Draw a Mermaid `erDiagram` with keys and real cardinalities, then write the DDL fragments that enforce the two "at most one open" rules.

<details><summary>Answer</summary>

```mermaid
erDiagram
  TITLES ||--o{ BOOK_COPIES : "has copies"
  MEMBERS ||--o{ LOANS : borrows
  BOOK_COPIES ||--o{ LOANS : "lent in"
  MEMBERS ||--o{ RESERVATIONS : places
  TITLES ||--o{ RESERVATIONS : "reserved for"
  TITLES {
    bigint id PK
    char isbn13 UK "nullable"
    text name
  }
  BOOK_COPIES {
    bigint id PK
    bigint title_id FK
    text barcode UK
  }
  MEMBERS {
    bigint id PK
    text card_no UK
    text name
  }
  LOANS {
    bigint id PK
    bigint copy_id FK
    bigint member_id FK
    timestamptz loaned_at
    timestamptz due_at
    timestamptz returned_at "null while open"
  }
  RESERVATIONS {
    bigint id PK
    bigint member_id FK
    bigint title_id FK
    timestamptz created_at
    timestamptz fulfilled_at "null while waiting"
  }
```

Cardinality reasoning: a title has zero or more copies (`||--o{`; the copy side is optional because a title may have none); a copy belongs to exactly one title. A member has zero or more loans and each loan has exactly one member and one copy. Loans are a separate entity (not a column on the copy) because the relationship has its own attributes and history; making it M:N with attributes is the associative-entity pattern.

The "at most one open" rules are partial unique indexes on the rows where the closing timestamp is null:

```sql
CREATE UNIQUE INDEX loans_one_open_per_copy      ON loans (copy_id)            WHERE returned_at IS NULL;
CREATE UNIQUE INDEX reservations_one_waiting     ON reservations (member_id, title_id) WHERE fulfilled_at IS NULL;
```

Both were run on PostgreSQL 16: a second open loan of the same copy fails with `duplicate key value violates unique constraint "loans_one_open_per_copy"`, and succeeds after the first loan's `returned_at` is set. Also add `CHECK (due_at > loaned_at)` and `CHECK (returned_at IS NULL OR returned_at >= loaned_at)`.

Rejected: `copies.is_borrowed boolean` (a denormalized flag that can disagree with the loans table; the partial index makes the loans table authoritative).
</details>

---

## Drill 7: ERD from requirements (conference schedule)

Requirements:

* A conference has rooms (name unique, capacity at least 1).
* A talk has a title and may be unscheduled; if scheduled it has exactly one room and a time range.
* Talks have one or more speakers, a speaker can give several talks, and each (talk, speaker) pair has a role: `speaker`, `keynote`, `panelist` or `moderator`.
* Two talks may not overlap in time in the same room.
* A speaker may not be in two overlapping talks.

Draw the ERD, then give the DDL that enforces the last two rules in the database.

<details><summary>Answer</summary>

```mermaid
erDiagram
  ROOMS |o--o{ TALKS : hosts
  TALKS ||--|{ TALK_SPEAKERS : "has"
  SPEAKERS ||--o{ TALK_SPEAKERS : "gives"
  ROOMS {
    int id PK
    text name UK
    int capacity
  }
  TALKS {
    bigint id PK
    text title
    int room_id FK "null when unscheduled"
    tstzrange during "null when unscheduled"
  }
  SPEAKERS {
    bigint id PK
    text name
  }
  TALK_SPEAKERS {
    bigint talk_id PK, FK
    bigint speaker_id PK, FK
    text role
    tstzrange during "copy of the talk's range"
  }
```

Cardinalities: `ROOMS |o--o{ TALKS` reads "a talk has zero or one room; a room hosts zero or more talks". A talk has at least one speaker (`||--|{`: not enforceable by a plain constraint; say so, the usual answer is "enforced in the transaction that creates a talk, or a deferred constraint trigger"). `TALK_SPEAKERS` is the associative entity of the many-to-many, carrying `role`.

Room overlap is an exclusion constraint (needs the `btree_gist` extension for the `=` on an integer):

```sql
CREATE EXTENSION IF NOT EXISTS btree_gist;
CREATE TABLE talks (
  id      bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  title   text NOT NULL,
  room_id int REFERENCES rooms,
  during  tstzrange,
  CONSTRAINT talks_sched_ck CHECK ((room_id IS NULL) = (during IS NULL)),
  CONSTRAINT talks_no_room_overlap EXCLUDE USING gist (room_id WITH =, during WITH &&),
  CONSTRAINT talks_id_during_uq UNIQUE (id, during));
```

Nulls never conflict in an exclusion constraint, so unscheduled talks are unaffected.

A speaker overlap rule needs the time range on the row that carries the speaker. Copy `during` into `talk_speakers` and tie it to the talk with a composite foreign key so the copy cannot drift, then exclude per speaker:

```sql
CREATE TABLE talk_speakers (
  talk_id    bigint NOT NULL,
  speaker_id bigint NOT NULL REFERENCES speakers,
  role       text   NOT NULL CHECK (role IN ('speaker','keynote','panelist','moderator')),
  during     tstzrange,
  PRIMARY KEY (talk_id, speaker_id),
  FOREIGN KEY (talk_id, during) REFERENCES talks (id, during),
  CONSTRAINT speaker_no_overlap EXCLUDE USING gist (speaker_id WITH =, during WITH &&));
```

Tested on PostgreSQL 16: an overlapping talk in room 1 is rejected by `talks_no_room_overlap`; adding the same speaker to an overlapping talk is rejected (here by `speaker_no_overlap`; a `during` that differs from the talk's would be rejected by the composite foreign key). Cost: the range is stored twice (a deliberate, FK-guarded denormalization) and rescheduling a talk must update both tables, in one transaction, or use `ON UPDATE CASCADE` on the composite FK.
</details>

---

## Drill 8: Key choice

For each case pick a primary key and say why. Options: natural key, surrogate `bigint` identity, UUIDv4, UUIDv7 (time-ordered). State what else you add (unique constraints).

a. `countries` (ISO 3166 alpha-2 codes, about 250 rows, referenced from many tables).
b. `users` (sign-up by e-mail, e-mail can change, GDPR erasure possible).
c. `order_items` (lines of an order, nothing else references a line).
d. `books` where the business thinks "ISBN is our key".
e. `events` written by five services and by mobile clients offline, merged later, 2 billion rows per year.
f. `products` whose SKU is assigned by suppliers and is occasionally renamed.

<details><summary>Answer</summary>

a. **Natural `char(2)` code.** Immutable in practice, tiny (3 bytes with the varlena header on the child tables, against 8 for a `bigint`), human-readable in every referencing row, no lookup join needed to read a country. Add `CHECK (code = upper(code))`. Revisit only if the standard's rare reassignments become a concern; then use `ON UPDATE CASCADE`.

b. **Surrogate `bigint` identity**, plus `UNIQUE (lower(email))`. E-mail changes (an FK to it would cascade across every child), is personal data (it must be erasable without touching keys), and is a unique attribute, not an identity.

c. **Composite natural key `(order_id, line_no)`.** The line has no identity outside its order, nothing references it, and the key doubles as the clustering/lookup key for "lines of order X" (no extra index). If later something (returns, shipments) must reference a single line, the composite FK still works; add a surrogate only if several tables would carry a wide composite.

d. **Surrogate `bigint`**, with `isbn13 char(13) UNIQUE` (nullable). Old books and non-books have no ISBN; different editions and re-printed numbers exist; ISBNs have been reassigned and mistyped. A key must be present, stable and unique; ISBN guarantees none of these.

e. **UUIDv7** (client or service generated). A central sequence does not exist for offline writers and would be a coordination point; UUIDv4 would work but its random order scatters inserts across the whole index (about 70 percent leaf fill, constant cache misses; see drill 10), while v7's time prefix keeps inserts at the right edge like a sequence. Cost: 16 bytes instead of 8 in the row and in every FK column and index.

f. **Surrogate key**, `sku text UNIQUE`. A renamed SKU on a natural key means rewriting every `order_items` row that references it (or `ON UPDATE CASCADE` locking them); on a surrogate key it is a single-row update.

Recompute check: six cases, one natural scalar, one natural composite, three surrogate bigint, one UUIDv7.
</details>

---

## Drill 9: Index size arithmetic (and the alignment trap)

An `events` table has 200,000,000 rows. You are considering `CREATE INDEX ON events (tenant_id, created_at)` with `tenant_id bigint` and `created_at timestamptz`.

1. Estimate the index size.
2. Your colleague says "make `tenant_id` an `int` and save 4 bytes per entry". What is the new size?
3. What if the index is on `(tenant_id int, kind int)` (two 4-byte columns)?
4. The table itself is 30 GB. The server has 16 GB RAM and 4 GB `shared_buffers`: comment on whether the index from step 1 stays cached.

<details><summary>Answer</summary>

1. Entry = 8-byte header + 8 + 8 = 24 bytes (already a multiple of 8) + 4-byte line pointer = **28 bytes**. 200,000,000 x 28 = 5,600,000,000 B. At 90 percent fill: 5,600,000,000 / 0.9 = **6,222,222,222 B, about 6.2 GB** (5.8 GiB). Interior pages add about 1 percent.
2. `int` (4 bytes) followed by `timestamptz` (8-byte aligned): 4 bytes of data, 4 bytes of padding, 8 bytes: data 16 bytes. Entry = 8 + 16 = 24, +4 = **28 bytes, no saving**. The same if the order is `(created_at, tenant_id)`: 8 + 4 = 12 data, tuple 20, rounded up to 24, +4 = 28. Alignment makes the 4 saved bytes vanish.
3. Data = 4 + 4 = 8 bytes; tuple = 8 + 8 = 16 (a multiple of 8); +4 = **20 bytes**. 200,000,000 x 20 / 0.9 = 4,444,444,444 B, **about 4.4 GB**, 29 percent smaller than the 28-byte entry. A saving needs the whole key to fit an 8-byte class: pack small columns together.
4. 6.2 GB does not fit in 4 GB of `shared_buffers`, but it can fit in the 12 GB the OS page cache can hold (Postgres relies on both). Whether it stays hot depends on the access pattern: a tenant-prefixed index with a skewed tenant distribution only needs its hot tenants' pages cached. State the working set, not the total size, when you reason about cache; then measure `pg_stat_io` or `Buffers: shared read` in `EXPLAIN (ANALYZE, BUFFERS)` (Lab 1).

Recompute check: 24 + 4 = 28; 200e6 x 28 = 5.6e9; 5.6e9 / 0.9 = 6.22e9. 16 + 4 = 20; 200e6 x 20 = 4e9; 4e9 / 0.9 = 4.44e9.
</details>

---

## Drill 10: bigint versus UUIDv4 primary key at 500 million rows

A table has 500,000,000 rows. Compare the primary key index and the heap column for `bigint` versus `uuid`.

1. PK index size for `bigint` (built or filled in order, 90 percent leaf fill).
2. PK index size for `uuid` filled in order (UUIDv7-like, 90 percent).
3. PK index size for UUIDv4 (random inserts, about 70 percent fill).
4. The extra heap bytes for the key column.
5. Total extra storage of UUIDv4 versus `bigint` for this table alone.

<details><summary>Answer</summary>

1. Entry = 8 + 8 = 16, +4 = 20 bytes. 500,000,000 x 20 = 10,000,000,000 B; / 0.9 = **11.11 GB**.
2. Entry = 8 + 16 = 24, +4 = 28 bytes. 500,000,000 x 28 = 14,000,000,000 B; / 0.9 = **15.56 GB** (1.4x).
3. 14,000,000,000 / 0.7 = **20.0 GB** (1.8x of the bigint index). Random inserts split pages all over the tree, leaving them partly empty, and every insert touches a random leaf (read amplification once the index exceeds memory).
4. The key column is 16 bytes (`uuid`, no alignment requirement) versus 8 bytes (`bigint`, 8-byte aligned). With the key first and other 8-byte columns after it, no padding changes, so the difference is 8 bytes per row: 500,000,000 x 8 = **4.0 GB** more heap.
5. Index delta: 20.0 - 11.11 = 8.89 GB; heap delta 4.0 GB. **About 12.9 GB extra** for the PK alone, before counting every child table's foreign key column and the indexes on them (each repeats the 8-byte-per-row and 8-bytes-per-entry penalty), and before the write-amplification effect: random inserts dirty far more pages, so full-page-image WAL after each checkpoint grows (lesson 6.2; Lab 3 measures it).

Recompute check: 500e6 x 20 = 10e9 -> 11.11e9; 500e6 x 28 = 14e9 -> 15.56e9 (/0.9) and 20e9 (/0.7); 500e6 x 8 = 4e9; 8.89 + 4.0 = 12.89.
</details>

---

## Drill 11: Row width, column order and padding

A table (all columns `NOT NULL`, so no null bitmap) is declared in this order:

`a boolean, b bigint, c boolean, d bigint, e int, f boolean`

1. Compute the tuple size and the space per row including the line pointer.
2. Reorder to remove padding and recompute.
3. For 100,000,000 rows, how many pages and how many GB does each layout need, and what does the reorder save?

<details><summary>Answer</summary>

1. Offsets from the start of the tuple (header 24): `a` at 24 (1 byte, ends 25); `b` needs 8-byte alignment: 32 to 40; `c` at 40 (ends 41); `d` aligned: 48 to 56; `e` aligned to 4: 56 to 60; `f` at 60 (ends 61). Tuple length 61, allocated size rounded up to 64. With the 4-byte line pointer: **68 bytes per row**. Padding: 7 bytes (25 to 32) + 7 bytes (41 to 48) = 14 bytes, plus 3 bytes of final rounding.
2. Order `b, d` (8-byte), then `e` (4-byte), then `a, c, f` (1-byte): data 8 + 8 + 4 + 3 = 23 bytes; tuple 24 + 23 = 47, rounded to 48; +4 = **52 bytes per row**. A saving of 16 bytes per row (24 percent).
3. Rows per page: floor(8,168 / 68) = 120 versus floor(8,168 / 52) = 157. Pages: ceil(100,000,000 / 120) = 833,334 pages = **6.83 GB**; ceil(100,000,000 / 157) = 636,943 pages = **5.22 GB**. The reorder saves 196,391 pages = **1.61 GB** (23.6 percent of the heap), and the same percentage fewer pages to cache, vacuum and scan.

Recompute check: 61 -> 64, +4 = 68; 47 -> 48, +4 = 52; 8,168 / 68 = 120.1; 8,168 / 52 = 157.1; 833,334 x 8,192 = 6.83e9; 636,943 x 8,192 = 5.22e9; difference 1.61e9. (Check it on your own machine with `pg_column_size` and `pg_relation_size`; lab 1 does the same exercise.)
</details>

---

## Drill 12: When does the planner stop using an index?

`orders` has 10,000,000 rows of 84 bytes (including line pointer) in the heap. The query selects `k` rows by a column whose matching rows are scattered uniformly at random over the table (no correlation). Use this simplified cost model: a sequential scan costs one unit per page; an index scan costs `random_page_cost` units per distinct heap page fetched; ignore index page costs and CPU.

1. Compute the table size in pages.
2. For `k = 10,000` and `k = 500,000` rows, how many distinct heap pages does an index scan touch? Use expected distinct pages `P x (1 - e^(-k/P))`.
3. With `random_page_cost = 4.0`, at what `k` do the two plans cost the same? What fraction of the table is that?
4. Repeat with `random_page_cost = 1.1` (typical for SSD).

<details><summary>Answer</summary>

1. Rows per page: floor(8,168 / 84) = 97. Pages `P` = ceil(10,000,000 / 97) = **103,093** (844.5 MB).
2. `k = 10,000`: `k/P = 0.0970`; `e^(-0.0970) = 0.9076`; distinct pages = 103,093 x 0.0924 = **about 9,530**. Index cost 4.0 x 9,530 = 38,120 versus sequential 103,093: the index wins. `k = 500,000`: `k/P = 4.85`; `e^(-4.85) = 0.0078`; distinct pages = 103,093 x 0.9922 = **about 102,286**: the index scan touches almost every page, at 4.0 each = 409,144 versus 103,093: the sequential scan wins by about 4x.
3. Break-even when `random_page_cost x pages = P`, i.e. pages = P / 4.0 = 25,773. Solve `1 - e^(-x) = 0.25` with `x = k/P`: `x = -ln(0.75) = 0.2877`; `k = 0.2877 x 103,093 = ` **about 29,660 rows, 0.30 percent of the table**.
4. Pages = P / 1.1; `1 - e^(-x) = 1/1.1 = 0.9091`; `x = -ln(0.0909) = 2.398`; `k = 2.398 x 103,093 = ` **about 247,200 rows, 2.5 percent**. Cheap random I/O moves the crossover by a factor of 8 toward index scans.

Caveats to say aloud: real costs include index page reads and CPU per tuple; a bitmap heap scan sits between the two plans (sorted page order, one visit per page); correlated data (for example `created_at` against insertion order) touches far fewer pages than the uniform model; and the planner needs correct statistics (`ANALYZE`) to know `k` at all. The practical lesson is the same as lesson section 5: an index on a low-selectivity predicate (`status`) is usually not used, and a partial or composite index is.

Recompute check: 8,168/84 = 97.2; 10e6/97 = 103,092.8; ln(0.75) = -0.28768; 0.28768 x 103,093 = 29,658 (rounded to 29,660); ln(1/11) = -2.3979; 2.3979 x 103,093 = 247,206.
</details>

---

## Drill 13: Denormalization decision (rating summary)

A shop has 2,000,000 products and 40,000,000 reviews (average 20 per product, but one viral product has 400,000). Product pages are read 3,000 times per second; reviews are written 20 per second. Every page shows the average rating and the review count.

1. Option A: compute `avg(rating)` and `count(*)` from `reviews` on every page view. Estimate row visits per second for the typical case and when 5 percent of views hit the viral product.
2. Option B: store `review_count` and `rating_sum` in a separate table updated in the review-writing transaction. Estimate the write load and the read cost, and describe the failure mode.
3. Decide, and say what you monitor.

<details><summary>Answer</summary>

1. Typical product: about 20 rows per request (an index on `reviews(product_id)` plus heap fetches or an index-only scan with `rating` included): 3,000 x 20 = **60,000 row visits per second**, comfortable on a single node. Viral product: 5 percent of 3,000 = 150 views per second x 400,000 rows = **60,000,000 row visits per second**: 1,000 times the rest of the workload combined, impossible on one node. The average case is fine; the tail kills it. (Averages are the wrong statistic for skewed data: size for the maximum.)
2. Writes: 20 reviews per second, each also updating one summary row: 20 extra row updates per second, spread across products; even if the viral product gets 5 percent of the reviews that is 1 update per second on its row, far below any row-lock limit (drill 14). Read: one primary-key lookup of the summary row, independent of the number of reviews. Store the **sum and the count**, not the average: the average cannot be updated incrementally without them (`new_avg` needs `old_count`), and sum and count are exactly additive. Failure mode: drift. A code path that inserts a review without updating the summary (an import script, a moderation delete) leaves them inconsistent forever.
3. **Option B**, in the same transaction as the review insert/delete (or a trigger if several writers exist), plus a reconciliation job: compare `review_count` and `rating_sum` with `count(*)` and `sum(rating)` per product on a schedule (or per changed product) and alert on any difference; the repair is a recomputation. Monitor the drift count (target 0), the p99 of the review-insert transaction (the extra update must not add more than about 1 ms) and dead tuples on the summary table (frequently updated rows: keep `fillfactor` at about 70 for HOT updates). If the review write rate rose by 100x, the viral product's single row becomes a hot row; see drill 14.

Recompute check: 3,000 x 20 = 60,000; 3,000 x 5% = 150; 150 x 400,000 = 60,000,000; 60,000,000 / 60,000 = 1,000.
</details>

---

## Drill 14: A hot counter row

An enterprise customer's `account_stats` row holds `order_count`, incremented in every order-placing transaction for that account. Peak: 2,000 orders per second for the account. Each transaction holds the row lock on that counter from the moment of the `UPDATE` until commit.

1. If the `UPDATE` is the first statement of a 3 ms transaction, what is the ceiling on transactions per second for that row?
2. If it is the last statement and the commit takes 1 ms?
3. How many counter shards (rows) are needed at 3 ms to sustain 2,000 per second? What do you actually choose?
4. Name two alternatives that avoid a hot row entirely.

<details><summary>Answer</summary>

1. Updates to one row serialize on its lock: the throughput ceiling is 1 / hold time = 1 / 0.003 = **333 transactions per second**. At 2,000 per second the queue grows without bound (utilization 2,000 / 333 = 6.0).
2. Hold time 1 ms: **1,000 per second**: still below 2,000 (utilization 2.0), but the ordering change tripled the ceiling for free. Rule: touch hot rows last.
3. Each shard row sustains 333 per second; 2,000 / 333.3 = 6.0, so **6 shards give exactly zero headroom**. Choose **8** (ceiling 2,667 per second, 75 percent utilization at peak), or 12 for a 50 percent target. Each transaction updates `shard = (random or backend id) mod 8`; reads `SELECT sum(order_count)` over the 8 rows (cheap, 8 rows).
4. (a) Do not store the count: derive it with `count(*)` from `orders` when needed (an index-only scan on `orders(account_id)` if the count is rarely read) or from a cached value refreshed every few seconds. (b) Append-only: insert a `+1` delta row per order into a `counter_events` table and have a background job fold them into the total periodically (writes never conflict; reads add the unfolded tail). Both trade freshness for contention-free writes.

Recompute check: 1 / 0.003 = 333.3; 2,000 / 333.3 = 6.0; 1 / 0.001 = 1,000; 8 x 333.3 = 2,667; 2,000 / 2,667 = 0.75.
</details>

---

## Drill 15: Hierarchy model selection

Choose a model (adjacency list with recursive CTE, closure table, materialized path or `ltree`) and justify with numbers.

A. An org chart: 5,000 employees, depth at most 8, reorganizations weekly (a manager's team moves under another manager), "all reports of X" queried 10 times per second.
B. A product category tree: 50,000 nodes, average depth 4.5 (root = depth 1), maximum 8, "all products in category X or below" 1,000 times per second, categories restructured about 5 times per day.
C. A file system tree: 100,000,000 nodes, directory moves are common, a directory with 1,000,000 descendants is moved from a depth where it has 5 strict ancestors to one where it has 3. Mostly "list this directory's children".

For B give the closure table size. For C give the number of closure rows that a move rewrites versus the adjacency list.

<details><summary>Answer</summary>

A. **Adjacency list** (`parent_id`) with a recursive CTE. The tree is tiny: a subtree query visits at most 5,000 rows in at most 8 iterations, well within a millisecond-scale budget at 10 per second, and a reorganization is a one-row `UPDATE` (the whole moved team follows). Extra structures would cost complexity for no benefit.

B. **Closure table** (or `ltree`). It is read-heavy (1,000 subtree queries per second; a recursive CTE at that rate repeats the same traversal) and rarely modified, so pay at write time. Closure rows = sum over nodes of their depth (every node pairs with each ancestor and itself) = 50,000 x 4.5 = **225,000 rows**; at about 52 bytes per heap row (24 header + 8 + 8 + 4 for a depth column = 44, rounded to 48, +4) that is about 12 MB plus a primary key index of 225,000 x 28 / 0.9 = 7 MB. A subtree query is an index range scan on `(ancestor_id, descendant_id)` joined to `products`: no recursion. A restructure (5 per day) rewrites `S x (old + new ancestors)` rows for a subtree of size `S`, trivial at this size. `ltree` gives the same read speed with one column and a GiST/B-tree index, at the cost of path rewrites on a move and an extension dependency.

C. **Adjacency list** (with an index on `(parent_id, name)` for listing children). Closure-table cost of the move: delete the links from the subtree to its old strict ancestors, `S x 5 = 1,000,000 x 5 = 5,000,000` rows, and insert the links to the new strict ancestors, `S x 3 = 3,000,000` rows: **8,000,000 row writes** (plus index maintenance, WAL and locks) for what the user sees as one rename. Materialized path rewrites the path of all **1,000,000** descendants. Adjacency list: **1 row** updated. The price of adjacency is that "everything below X" needs a recursive traversal proportional to the subtree anyway, but that is a rare query here; the dominant operations (list children, move) are exactly what adjacency does best. At 100 million nodes the closure table itself would hold 100,000,000 x average depth (say 10) = 1 billion rows: another reason to reject it.

Recompute check: 50,000 x 4.5 = 225,000; 225,000 x 52 = 11.7 MB; 225,000 x 28 / 0.9 = 7.0 MB; 1,000,000 x 5 = 5,000,000; 1,000,000 x 3 = 3,000,000; 5,000,000 + 3,000,000 = 8,000,000.
</details>

---

## Drill 16: Migration ordering (splitting a column on a live table)

`users` has 100,000,000 rows and `full_name text NOT NULL`. You must replace it with `first_name` and `last_name` (both `NOT NULL`) with no downtime; the application is deployed in rolling fashion, so old and new code run at the same time. Here are eight steps in scrambled order:

* (a) Backfill both new columns from `full_name` in batches.
* (b) Deploy code that stops writing `full_name`.
* (c) Add `first_name` and `last_name` as nullable columns.
* (d) Drop `full_name`.
* (e) Deploy code that writes `full_name`, `first_name` and `last_name`, and still reads `full_name`.
* (f) Deploy code that reads `first_name` and `last_name` (still writing all three).
* (g) Verify that no row has a null new column, then enforce `NOT NULL` without a long scan under a strong lock.
* (h) Compare the new columns with `split_part(full_name, ...)` on rows written after step (e) to catch dual-write bugs.

1. Put the steps in a safe order and give the reason for each adjacency.
2. Name the lock each DDL step needs and how to keep it from queueing the whole table.
3. The backfill uses batches of 10,000 rows, each taking 100 ms and followed by a 50 ms pause. How long does it take?

<details><summary>Answer</summary>

1. **c, e, a, h, g, f, b, d.**
   * c first: adding nullable columns is a catalog-only change; old code ignores them.
   * e before a: after dual-write is deployed, no new row can be created without the new columns, so the backfill has a finite job. If the backfill ran first, rows written during the backfill would stay unfilled.
   * a, then h and g: h catches mistakes in the new writers; g needs the backfill finished. For g, add `CHECK (first_name IS NOT NULL AND last_name IS NOT NULL) NOT VALID` (instant), `VALIDATE CONSTRAINT` (scans the table but holds only `SHARE UPDATE EXCLUSIVE`, so writes continue), then `ALTER TABLE ... SET NOT NULL` (PostgreSQL 12 and later uses the validated check and skips the scan), then drop the check.
   * f after g: readers switch only when the data is complete and enforced. Still writing `full_name` keeps rollback possible (the old code can be redeployed).
   * b after f has soaked: nothing reads `full_name` any more. Only now is it safe to stop writing it. (If b came before f, a still-running old reader would see stale names.)
   * d last: dropping the column is a catalog change, but it cannot be undone, so it follows a soak period and a backup.
   Wrong orders and their failure: `NOT NULL` before backfill fails (or blocks) on existing rows; dropping `full_name` before f breaks running readers; deploying the dual write after the backfill leaves a gap.
2. c: `ACCESS EXCLUSIVE`, very short, but it queues behind any long transaction and then blocks everything behind it: set `lock_timeout = '2s'` and retry. a: row locks only. g: `ADD CONSTRAINT ... NOT VALID` takes a brief `ACCESS EXCLUSIVE` (same `lock_timeout` rule), `VALIDATE` takes `SHARE UPDATE EXCLUSIVE`, `SET NOT NULL` a brief `ACCESS EXCLUSIVE` (no scan). d: brief `ACCESS EXCLUSIVE`, same rule.
3. 100,000,000 / 10,000 = 10,000 batches; each takes 0.10 + 0.05 = 0.15 s: 10,000 x 0.15 = 1,500 s = **25 minutes**. The update writes 100,000,000 new row versions: if the new columns are unindexed, updates can be HOT when pages have free room (fillfactor); otherwise the table roughly doubles on disk until vacuum catches up. Watch dead tuples, WAL volume and replica lag during the run, and make the batch size adaptive if lag grows.

Recompute check: 8 steps; 10^8 / 10^4 = 10^4; 0.1 + 0.05 = 0.15; 10^4 x 0.15 = 1,500; 1,500 / 60 = 25.
</details>
