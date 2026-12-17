# Agent golden eval

`agent-golden-eval` is a standalone, local-first evaluator for living 30-day
agent evaluation sets. The Rust binary owns ingestion, redaction, storage,
evaluation, clustering, graduation, and exports. Python and TypeScript SDKs
call that binary; they do not reimplement evaluation.

## Build

```powershell
cargo build --release
```

## Use

```powershell
target\release\agent-golden-eval ingest --input fixtures\valid-run.json --store .golden-store --kit eval-kit.yaml
target\release\agent-golden-eval evaluate --store .golden-store --kit eval-kit.yaml
target\release\agent-golden-eval cluster --store .golden-store --kit eval-kit.yaml --min-volume 15 --drop-bps 300
target\release\agent-golden-eval bundle --store .golden-store --kit eval-kit.yaml --out correction-bundle.json
target\release\agent-golden-eval snapshot --store .golden-store
target\release\agent-golden-eval daily --store .golden-store --kit eval-kit.yaml
target\release\agent-golden-eval graduate --store .golden-store --kit eval-kit.yaml
target\release\agent-golden-eval benchmark --cases 500
```

The file collector accepts native `Run` JSON, an array of runs, or an OTLP
`resourceSpans` JSON export. The HTTP collector accepts OTLP JSON at
`POST /v1/traces`:

```powershell
target\release\agent-golden-eval serve --addr 127.0.0.1:4318 --store .golden-store
```

Run `agent-golden-eval --help` for every command.

## Evaluation

Each run receives deterministic assertions:

- A1 checks DAG order, sequence order, and parent references.
- A2 checks expected JSON schema shapes and grounding strings.
- A2 requires an input schema whenever a step has input; missing schemas fail closed.
- A3 checks principal propagation against allowed principals.
- A3 requires a nonempty principal and explicit allowed principals for every step.
- A4 checks numeric entailment within a supplied tolerance.
- A5 checks step, cost, and latency limits plus implicit failures from retries,
  HTTP 4xx/5xx, aborts, timeouts, and step limits.

Unapproved explicit corrections also fail evaluation. Correction bundles list
failed IDs, expected/actual diffs, and a patch proposal. The bundle is never
automatically applied and always requires human approval.

The feature-hash embedding implementation is deterministic and offline.
`EmbeddingProvider` and `Tier2Judge` traits provide integration seams. The CLI
also accepts `--judge-command <executable>`; it passes run and evaluation JSON
on stdin and records stdout as `tier2_result`. No hosted embedding or judge
provider ships in this repository. The tier-2 budget defaults to 100 per day
and is persisted by the evaluation command.

`cluster` reports current-week drift volume and previous-week pass-rate drops by
intent. The default emerging-intent threshold is 15 traces and regression drop
threshold is 3 percentage points. The command can be scheduled daily by CI or
the host.

## Retention and graduation

The store retains 30 days, caps at 1,000 runs, and partitions capacity 40%
happy paths, 40% failures/corrections, and 20% edge cases. Daily JSON snapshots are
create-once. A snapshot is rejected if that day's snapshot already exists.
`purge` deletes expired active records and expired snapshot files rather than
rewriting retained snapshots.

`daily` combines purge, immutable snapshot creation, clustering, and graduation
evaluation for a host scheduler. Repeating it on the same day does not replace
the snapshot.

Graduation requires at least 500 runs, a 98% pass rate, zero unauthorized
violations, a 95% canonical-path rate, and a 30-day window. It still reports
that human approval is required.

`export-dag` produces DAG YAML for downstream review.

## Tool payloads and external services

Fixtures pin representative tool requests and responses in versioned JSON.
They do not contact tools. The repository has no hosted benchmark, production
SLA, network judge, cloud storage, or tracing backend claim. OTLP ingestion is
JSON-only; protobuf OTLP, distributed multi-collector transport, and
timezone-offset normalization in non-UTC RFC 3339 timestamps are not
implemented. PII redaction is key-based and regex-free; it is a safety filter,
not a guarantee of complete data classification.

## SDKs

Python:

```python
from agent_golden_eval import GoldenEval
result = GoldenEval(r"target\release\agent-golden-eval").evaluate(".golden-store")
```

TypeScript:

```ts
import { GoldenEval } from "./sdk/typescript";
const result = new GoldenEval("target/release/agent-golden-eval")
  .evaluate(".golden-store");
```

Set the executable path to an installed binary on `PATH`, the default, or a
repository build.

## Development

```powershell
cargo fmt --check
cargo test --offline
cargo clippy --offline --all-targets -- -D warnings
python -m py_compile sdk\python\agent_golden_eval\__init__.py
node --check sdk\typescript\index.js
```
