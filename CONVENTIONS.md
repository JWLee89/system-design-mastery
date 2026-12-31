# Authoring conventions (for curriculum authors; learners can skip)

Goal: a rigorous, hands-on self-study curriculum for system design and architecture. Learners build and
break real things: they generate millions of rows and requests, run databases, load balancers and queues in
Docker, inject failures, measure, and write design documents.

## Language policy
* **Exercises and projects are language-agnostic.** They are specified by observable behaviour: HTTP APIs,
  SQL schemas, CLI/file formats, metrics, and measurable acceptance criteria. The learner may use any
  language. Never require a specific language or framework in an exercise.
* **Code examples in lessons are Rust** (edition 2024, std only unless a snippet is clearly marked
  "illustrative, uses crate X"). Prefer small, compiling snippets that show a mechanism (a token bucket, a
  consistent-hash ring, a WAL append, a circuit breaker). Verify every Rust snippet compiles with
  `rustc --edition 2024`. SQL, YAML, shell and config snippets are fine where they are the natural form.
* Shell and Docker Compose are the glue for labs. Reference tools by CLI (`sdm ...`) not by language.

## Per-module layout
```
modules/NN-slug/
  README.md      lesson: why it matters, mental models, mechanisms, trade-off tables, failure modes, numbers
  labs.md        hands-on labs (6-12), each: goal, setup (commands), tasks, what to measure, expected
                 observations (ranges, not exact), "break it" step, reflection questions
  project.md     one realistic multi-session project with requirements, load profile, SLOs, milestones,
                 acceptance tests, stretch goals, and a design-doc template section to fill in
  drills.md      estimation and reasoning drills (back-of-envelope, "what happens when X fails", diagrams
                 to redraw from memory) with worked answers in <details>
  review.md      self-check questions with answers in <details>, plus 3-5 interview-style prompts with
                 a scoring rubric
```
Optional: `diagrams/` (Mermaid in markdown preferred; GitHub renders ```mermaid blocks), `data/`.

## Lesson depth (README.md, 4,000-7,000 words)
1. Why it matters / what goes wrong in production without it
2. Mental model first (analogy, ASCII or Mermaid diagram)
3. Mechanisms, precisely (what the system actually does; real numbers; complexity)
4. Trade-offs as tables (option, strengths, weaknesses, when to choose, when NOT to)
5. Failure modes and how they present (symptoms, metrics, root causes, mitigations)
6. Real-world references (name real systems and papers ONLY when certain they exist: e.g. Dynamo, Bigtable,
   Spanner, Raft, Kafka, Postgres MVCC, Redis, HAProxy docs; cite by title/author/year, no invented URLs)
7. Rust examples (see language policy)
8. Day-by-day plan (1.5-3 h/day)
9. Anti-patterns and interview traps
10. Further reading (books/papers you are certain exist: Designing Data-Intensive Applications (Kleppmann),
    Site Reliability Engineering (Google), Database Internals (Petrov), The Art of Capacity Planning, etc.)

## Rigor requirements
* Quantify. Use latency/throughput/size numbers with units and state assumptions. Where a number is
  hardware-dependent, say so and tell the learner how to measure on their machine.
* Every claim about a system's behaviour must be one you are certain of; flag uncertainty explicitly.
* Every lab has a **falsifiable expectation** and a **"break it" step** (inject failure, overload, or
  corrupt something and observe).
* Every project ends with a **design document** (template in `templates/design-doc.md`) with sections
  Requirements, Estimation, API, Data model, Architecture, Trade-offs considered, Failure analysis,
  Capacity plan, Rollout, Open questions.
* Use the shared datasets and tools (below) instead of inventing ad-hoc data.

## Shared tooling contract
See `tools/CONTRACT.md` (CLI of the `sdm` binary) and `infra/README.md` (Docker Compose stacks, ports).
Modules must only use flags that exist in the contract. Request new flags by adding them to a
"Tool requests" list at the bottom of the module's labs.md and do not invent them.

## Diagrams
Mermaid `erDiagram`, `flowchart`, `sequenceDiagram` blocks. ERDs must be real, with cardinalities and keys.

## Style
Direct, senior-engineer tone. No filler. Tables for comparisons. Ranges for measurements. British or American
spelling consistently (American). No emojis.
