# system-design-mastery: notes for Claude sessions

Self-study system design curriculum. Read CONVENTIONS.md (authoring rules) and tools/CONTRACT.md (the `sdm` CLI) before writing anything.

## State (complete)
* 18 modules in modules/ (00-14, 15a, 15b, 16), each with README (lesson), labs, project, drills, review. Templates in templates/. Compose stacks in infra/compose. Rust toolbox `sdm` in tools/ (std-only, 46 tests).
* Remaining wishes live in each labs.md under `## Tool requests` (items marked IMPLEMENTED: are done). Lab expected ranges are estimates, not measurements; 20M-row scale and some fixes (module 04 project C01/C03/C04/C05) never run; only tested on macOS.

## Rules that cost tokens to rediscover
* Exercises are language-agnostic (HTTP/SQL/CLI/files). Code EXAMPLES in lessons are Rust, edition 2024, and must compile.
* `gen` is a reserved word in edition 2024: generator code is tools/src/generate (CLI command is still `sdm gen`).
* After editing docs that mention `sdm`, run: `cd tools && cargo build --release && cd .. && python3 scripts/check_sdm_flags.py tools/target/release/sdm` (must print 0 mismatches; lines under `## Tool requests` are skipped). Never invent flags: add them to Tool requests.
* Check all Rust snippets compile: extract ```rust blocks and run `rustc --edition 2024 -A warnings` (blocks without `fn main` as `--crate-type lib`). Last run: 80/80 pass.
* `docker compose -f infra/compose/X.yml config -q` validates a stack without a daemon.
* macOS: `grep -E` has no `\b` (use plain patterns); `sed -i` needs `''`; `pdftotext` is not installed.
* GitHub repo is SHA-1 (an earlier SHA-256 repo broke pushes). Normal pushes only, never force.
* Token-saving workflow: one agent per module/feature, commit+push after EACH file (`git pull --rebase --autostash origin main && git push`), skip per-module reviewer agents unless asked. Full multi-agent runs cost millions of tokens.

## Next steps (pick one)
1. Run labs end to end (start with modules 03/04: SQL fallbacks need only Docker) and fix what breaks.
2. Implement remaining Tool requests (gen geo, gen tenants, util pwhash/timeline/topk, schedule syntax `at=,len=`, util burn --simulate).
3. Linux check of labs and tools.
