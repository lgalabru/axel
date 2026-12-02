# RFD 0009: A Rust scanner for agent skills

State: discussion
Authors: Ludo · Started: 2026-12-02

## Problem

Could we build SkillSpector-like inspection into Axel without shipping a Python
runtime or an agent framework? Skills carry instructions, scripts and references.
Axel installs whole directories and injects standing skills into system prompts.
A pinned Git revision establishes identity, but says nothing about behavior.

The [source study](../RESEARCH.md#skillspector-2026-12-02) describes the reference
implementation. This proposal does not change launch behavior or public APIs.

## Sketch

Build a reusable `axel-scan` library with a thin CLI adapter. Start with explicit
local directory scans. Keep acquisition, analysis and installation separate.
A proposed command is `axel skills scan ./skills/example --format json`.
Before implementation, specify its types and exit codes in `docs/CONTRACTS.md`.

| Stage | Proposed Rust implementation | Boundary |
|---|---|---|
| Inventory | Iterative `std::fs` traversal into a private snapshot | No scripts, hooks, package installs or MCP server startup |
| Context | Shared immutable bytes, parsed frontmatter, relative paths and source offsets | Strict decoding; record unsupported content |
| Static analysis | Fixed analyzer registry, bounded pattern matches, typed findings | No dynamic plugin loading |
| Semantic review | Optional HTTP adapter with structured responses | Explicit opt-in to send source; no tools or filesystem access |
| Report | `serde` JSON, terminal text, later SARIF | Findings and completeness remain separate |
| Policy | Deterministic evaluator of report and selected profile | Model output cannot erase evidence or authorize installation |

Use workspace `serde`, `serde_json`, `thiserror`, `sha2` and `clap`. Evaluate
`regex` for bounded lexical rules. Python patterns cannot be copied blindly:
lookarounds and backreferences need explicit rewrites and differential fixtures.
Keep an explicit rule enum and stable serialized IDs. Severity, analyzer status,
coverage reason and policy outcome are enums too. A finding records source span,
rule version, evidence and confidence. Confidence is not a calibrated probability.

Start with instruction overrides, hidden instructions, credential references,
exfiltration destinations, shell download-and-execute patterns and dependency
source redirection. These are review signals. Negated examples and security
training documents need benign fixtures. Preserve original offsets through any
Unicode normalization or reconstruction.

Python AST analysis is a separate milestone. Evaluate a Rust Python parser
against upstream fixtures before selecting it. Tree-sitter could give a common
syntax layer for shell and JavaScript, but does not supply name resolution or
taint analysis. Bound graph nodes, edges and worklist iterations if we add taint
tracking. YARA and OSV are optional later adapters, with separate coverage states.
Offline mode must never imply a fresh vulnerability database.

### Completeness and hostile inputs

Every discovered file and requested analyzer receives an outcome. Unsupported
scripts, archives, malformed manifests, unreadable files, limit exhaustion and
worker failures prevent a complete result for the affected profile. Empty input
is an invalid skill, not a successful scan. No findings means only that the
completed checks found nothing. Baselines may suppress display or policy findings,
but cannot suppress incomplete coverage.

Provisional limits, chosen for a small local-skill MVP: 1,024 entries, depth 32,
1 MiB per file, 16 MiB total bytes, 2,000 findings and 30 seconds per scan. Each
limit becomes a named constant with its rationale. Exceeding a limit emits an
incomplete report. These are design budgets, not measured capacity. No archive
expansion or remote traversal in the first release. Reject special files and
nested symlinks; an explicitly selected symlinked root can resolve once into the
snapshot. Use no-follow file opens and verify file identity around reads to
avoid path substitution races. Do not follow links based only on a path check.

Keep raw findings immutable. Semantic review adds annotations and its own status;
it cannot change completed coverage or discard static evidence. Bound requests,
response bytes, tokens, concurrency and retries. Invalid JSON, timeouts and
provider failures become visible partial outcomes. Do not use an ordinary Axel
agent session as the reviewer: its tools and ambient access are inappropriate
for adversarial skill content.

### Axel integration

The current seam is `crates/axel/src/cmd/launch.rs::install_skills`, after source
resolution and skill selection, before harness installation. Global standing
skills and team skills also need coverage. See the [launch flow](../DESIGN.md#the-launch-flow)
and `axel-config` skill contracts in `docs/CONTRACTS.md`.

Ship an explicit scan command first. A later install gate must scan and install
the same immutable snapshot. Current directory linking leaves a change-after-scan
window; a digest check followed by linking a mutable directory does not close it.
Do not silently change live skill-editing behavior. That tradeoff needs an ADR.
Cache by content digest, scanner version, rule-set version, scan profile and
external-data version. A Git ref or skill name alone is insufficient.

Proposed exit codes are 0 for completed checks below policy threshold, 1 for
policy rejection and 2 for invalid input or incomplete analysis. Human output
should say “no findings in completed checks”, never certify safety.

### Cost and delivery

At the 16 MiB input cap, three retained byte views would occupy roughly 48 MiB
before ASTs, findings and allocator overhead. At an assumed 100 MiB/s effective
read rate, bulk reads take about 160 ms; many small files may dominate instead.
Fifty full lexical passes would inspect 800 MiB, so reuse decoding and line
indices and measure before adding parallelism. Remote model latency and token
cost will dominate semantic mode. None of these estimates is a benchmark.

1. Specify contracts, implement inventory and completeness, then JSON output.
2. Add a small rule set with source spans and benign/adversarial fixtures.
3. Compare against pinned upstream static scans; classify every disagreement.
4. Add optional semantics and SARIF only after stable evidence identities exist.
5. Propose launch gating after corpus evaluation and snapshot-install design.

Acceptance requires deterministic output, no network in static mode, bounded
memory and wall time, and explicit incomplete outcomes on every rejected input.
Test boundary sizes, symlink swaps, FIFOs, invalid UTF-8, Unicode obfuscation,
truncation, parser failures and malicious model responses. Fuzz parsers and
inventory independently. Measure precision and recall per rule on a labeled
corpus, plus peak memory and p50/p95 latency. Upstream agreement alone is not
correctness. Run `cargo build --offline`, `cargo test --offline` and strict
Clippy on the eventual implementation.

## Open questions

- Standalone crate or Axel-only feature? Start with a library boundary and test
  whether the CLI can stay independent of launch and identity services.
- Which rule families earn an install block? Label representative personal and
  public skills with the owner before choosing thresholds.
- Can snapshot installation preserve the desired editing workflow? Prototype
  immutable copies and compare launch behavior with current linked directories.
- Which parser is viable offline? Check licensing, cached dependencies, grammar
  coverage and bounded parsing on the fixture corpus before adding one.
- How much does semantic review improve precision? Compare static-only and
  opt-in model results with cost, failure rate and adversarial prompts recorded.

## Risks

A Rust rewrite does not inherit upstream detection quality. Rule maintenance,
language semantics and false positives cost more than pipeline orchestration.
A scanner is itself exposed to hostile bytes. Shipping many parsers or native
signature engines broadens its attack surface. Remote review discloses source
and can be manipulated by it. Suppression can conceal real changes unless it is
bound to evidence and versions. A green report can create misplaced trust.

## What we learned

### 2026-12-02

The pinned source has a richer workflow than its development overview diagram:
dependency inspection and ledger finalization are explicit graph stages. The
best first transfer is its evidence and completeness model. Full detector parity
is a separate project. No scanner was executed and no accuracy or performance
claims were independently reproduced in this research.
