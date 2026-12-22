# Agent Golden Eval

Part of [Agent Kit](https://github.com/yeturis/agent-kit), a model-agnostic catalog of independent agent plugins and SDKs.

`agent-golden-eval` is a local OpenTelemetry collector and rolling evaluator for
any agent using the Rust, Python, or TypeScript framework wrapper. The Rust core
owns ingestion, redaction, storage, evaluation, clustering, graduation, and
exports. It does not make hosted calls.

**Turn live agent traces into a rolling evaluation set you can review.** Keep the collector local and the decision to graduate or apply a change explicit.

## Choose it when

- Production traces should become rolling 30-day evaluation cases instead of remaining in a collector with no feedback path.
- You want deterministic assertions, optional redaction, clustering, and reviewable correction bundles from the same local store.
- Graduation or patch application must remain explicit. The collector does not make hosted calls or silently approve a change.

Start with `cargo build --release`, then `cargo run --locked -- init --agent-id my-agent` to generate a kit. Pair it with [Agent Eval Gate](https://github.com/yeturis/agent-eval-gate) when a CI gate should evaluate the resulting cases independently.

## Build

```powershell
cargo build --release
```

## Plug-and-play setup

Generate a generic kit:

```powershell
target\release\agent-golden-eval init --agent-id my-agent
```

`init` reads `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`, then
`OTEL_EXPORTER_OTLP_ENDPOINT`, and `OTEL_SERVICE_NAME` when the equivalent CLI
options are absent. It appends `/v1/traces` to the base endpoint. It refuses to
overwrite an existing output.

Start the local collector:

```powershell
$env:AGENT_GOLDEN_EVAL_STORE = ".golden-store"
$env:AGENT_GOLDEN_EVAL_KIT = "eval-kit.yaml"
$env:AGENT_GOLDEN_EVAL_ADDR = "localhost:4318"
target\release\agent-golden-eval serve
target\release\agent-golden-eval health
```

The collector accepts OTLP JSON at `POST /v1/traces` and reports collector
health at `GET /health`.

Point any OpenTelemetry-instrumented agent at it:

```powershell
$env:OTEL_SERVICE_NAME = "my-agent"
$env:OTEL_EXPORTER_OTLP_PROTOCOL = "http/json"
$env:OTEL_EXPORTER_OTLP_ENDPOINT = "http://localhost:4318"
# Or use a complete endpoint:
$env:OTEL_EXPORTER_OTLP_TRACES_ENDPOINT = "http://localhost:4318/v1/traces"
```

Use the traces-specific variable when the exporter must send other OTLP
signals elsewhere. The Rust collector only implements OTLP JSON traces and does
not require an OTLP SDK or agent framework from this repository. For an agent
written in another language, use its standard OpenTelemetry SDK and OTLP/HTTP
JSON exporter with the variables above.

Python agent example using that environment:

```python
from opentelemetry import trace

tracer = trace.get_tracer("my-agent")
with tracer.start_as_current_span("agent.turn") as span:
    span.set_attribute("gen_ai.agent.intent", "answer-question")
    span.add_event("gen_ai.user.message")
```

Configure the agent's normal OpenTelemetry `TracerProvider` exporter from
`OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`. Agent Kit can discover the command,
configuration, required inputs, outputs, and failure behavior in
[`plugin.json`](plugin.json).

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

Run `agent-golden-eval --help` for every command.

`serve` can read its address, store, and kit from `AGENT_GOLDEN_EVAL_ADDR`,
`AGENT_GOLDEN_EVAL_STORE`, and `AGENT_GOLDEN_EVAL_KIT`. CLI flags take
precedence. `health` uses `AGENT_GOLDEN_EVAL_HEALTH_URL` or the configured
collector address.

The file collector accepts native `Run` JSON, an array of runs, or an OTLP
`resourceSpans` JSON export.

## Production signals

OTLP span attributes and events are normalized into explicit
`production_signals` records. Each record has `kind`, `timestamp`, `trace_id`,
`span_id`, `source`, and redacted `evidence`. Supported kinds are:

- `thumbs_down`: negative feedback or thumbs-down values.
- `edit`: edited or corrected agent output.
- `reprompt`: consecutive user prompt events within 60 seconds in the trace.
- `hitl_rejection`: rejected human approval.
- `retry`: a positive retry count or retry event.
- `error`, `aborted`, and `step_limit`: explicit or span-status failures.

Use semantic attributes such as `feedback.value`,
`response.edited`, `hitl.approval`, `retry.count`, `execution.step_limit`, or
events named `user.message`, `user.reprompt`, `response.edited`, and
`approval.rejected`. The parser also checks common attribute and event-name
variants. Sensitive keys and inline identifiers are redacted before persistence.
The parser does not treat redaction as complete data classification.

`daily` includes counts by signal type under `production_signals`.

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
GoldenEval().init("my-agent")
health = GoldenEval().health()
```

TypeScript:

```ts
import { GoldenEval } from "./sdk/typescript";
const result = new GoldenEval("target/release/agent-golden-eval")
  .evaluate(".golden-store");
new GoldenEval().init("my-agent");
const health = new GoldenEval().health();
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
python -m json.tool plugin.json
```
