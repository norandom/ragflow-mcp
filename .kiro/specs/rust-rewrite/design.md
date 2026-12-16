# Design: rust-rewrite

## Overview

One Rust crate at the repository root builds the binary `ragflow-claude-mcp`. It exposes the
eight v0.2.1 tools over stdio through the official SDK, calls RAGFlow with `reqwest`, and runs
query deepening in three levels (basic refinement, gap analysis, full optimization) through a
small chat-completion crate (`async-openai`), under one time budget per call. CI and the release
workflow build natively on Linux, Windows and macOS, on GitHub only. The Python implementation
stays on `main` and stays the released one until the Rust tests prove parity; then one commit
removes it.

### Goals

- Reranking is left out of this release, on the owner's decision of 2026-12-15 (decision 26): the
  server sends no `rerank_id`. It was the owner's first priority, and it is taken up again when
  the rerank model configuration of RAGFlow works on the owner's instance.
- A client cannot tell the binary from v0.2.1, apart from the changes in Requirement 8.
- A user installs by downloading a file: no Python, no uv, no checkout.
- Every behavior in `requirements.md` has a test that needs no network.
- `main` builds and passes on every commit of the move.

### Non-Goals

- New tools, options or transports.
- Reranking in this release (decision 26), and a rerank provider called by the server itself.
- Reproducing DSPy's prompts or its reasoning field.
- Porting the shell scripts, the Dagger module, `logging_config.py` or `upload_documents`.
- Publishing to crates.io. The MIT license allows it; this spec does not do it.
- Rust jobs on Gitea.

## Boundary Commitments

### This Spec Owns

The binary, its source, its tests and fixtures, the Rust CI and security jobs, the release
workflow, the removal of the Python implementation, and the install and development sections of
the documentation.

### Out of Boundary

The shell scripts, RAGFlow itself, the clients, the repository's branch and signing workflow.

### Allowed Dependencies

Runtime: `rmcp`, `reqwest`, `tokio`, `serde`, `serde_json`, `thiserror`, `tracing`,
`tracing-subscriber`. Development: `wiremock` and the crates already in the runtime set. Anything
else needs a line in this table.

| Crate | Version at 2026-12-07 | Features |
|---|---|---|
| `rmcp` | 3.12.1 | `default-features = false`, `base64`, `macros`, `server`, `schemars` (`server` implies `schemars` and `transport-async-rw`; the crate has no `transport-io` feature); `client` in addition under `[dev-dependencies]`, for the client end of the in-process session of the tests (task 4.1) |
| `reqwest` | 0.13.5 | `json`, default TLS (rustls); the client is built with the trust store of the operating system and with proxies disabled (task 2.1 confirms the feature names of 0.13.5) |
| `tokio` | 1.54.1 | `rt-multi-thread`, `macros`, `io-std`, `signal` |
| `serde` | 1.0.229 | `derive` |
| `serde_json` | 1.0.157 | `preserve_order`, `float_roundtrip` |
| `thiserror` | 2.0.21 | |
| `tracing`, `tracing-subscriber` | 0.1.44, 0.3.23 | `env-filter`, `fmt` |
| `async-openai` | 0.43.0 | `chat-completion` (which turns on `chat-completion-types` and `_api`) and the default `rustls`; the two provider calls of deepening only. Without `chat-completion` the crate compiles out its client, its config and the chat types. The entry of task 1.1, that the crate has no `chat-completion` feature, was wrong; corrected 2026-12-15, task 3.1 |
| the crates of the spec `agent-setup` | pinned in `.kiro/specs/agent-setup/design.md`, 2026-12-16 | The installer, the work model and the updater add `sha2`, `tempfile`, `fs-err`, `jsonc-parser`, `toml_edit`, `similar`, `which`, `etcetera`, `self_update`, `zipsign-api`, `ratatui`, `crossterm`, `indicatif`, `self-replace`, `winreg` and `windows-sys`, and `httpmock` and `zip` for the tests. `rmcp` gains `client` and `transport-child-process` in the runtime set, with `default-features = false` kept (task 1.2 of that spec) |

`async-openai` is the targeted crate the owner asked for in place of a DSPy counterpart. It adds
18 packages with the `chat-completion` feature (`research.md`, section 3, counted 10 for the
default features alone; measured 2026-12-15, task 3.1) and no `chrono`. Without it the same two
calls go over `reqwest` with about 40 lines of types; that changes `deepening/llm.rs` only. The
owner chose the crate (decision 11).

`float_roundtrip` makes a number parsed from a RAGFlow response print back as the same text, which
criterion 1.7 of the requirements needs for a similarity such as `0.8472131509780884`. Proxies
stay disabled because the HTTP client of v0.2.1 ignores proxy settings by default, and the trust
store stays the operating system's because a private authority that Python trusts must keep
working (decision 15).

### Revalidation Triggers

- A new major version of `rmcp`, or a change of the MCP specification it implements.
- A RAGFlow release that changes a documented response shape.
- An advisory that forces a change of the TLS backend.
- A changed answer to the decisions at the end of this document, which were taken on 2026-12-08.

## Architecture

### Existing Architecture Analysis

The Python package has three layers. `server.py` owns the tool list, the dispatcher, the config
file and the lazy client. `client/ragflow.py` owns HTTP, pagination, name lookup and the cache.
`dspy/deepening.py` owns the refinement loop. `common/` holds validators, the cache and
exceptions. Dependencies point downward only, so the same split works in Rust.

Four properties of the baseline shape the design:

- Results are passed through as JSON, not modeled. The port keeps them as `serde_json::Value`
  with `preserve_order`, so that unknown RAGFlow fields and their order survive.
- Errors are converted to text at one place, the dispatcher. The port keeps that boundary.
- The client is built on the first tool call, so a missing configuration is a per-call text
  error, not a startup failure.
- A RAGFlow body with a `code` other than 0 goes to the client as a result, except in the two
  listing methods. RAGFlow reports a failing rerank model exactly that way. The port closes this
  (Requirement 6, criteria 6.9 to 6.14).

### Architecture Pattern & Boundary Map

Layered, with one direction of dependency. The SDK is used in `mcp` only.

| Module | Responsibility | May use |
|---|---|---|
| `main` | logging, interrupt handling, the commands of the binary, start the stdio transport | `mcp`, `config`, `setup` |
| `mcp` | tool definitions, parameter schemas, dispatch, lazy client, result text | `rmcp`, everything below |
| `deepening` | provider client, prompts, the refinement loop | `ragflow`, `error` |
| `ragflow` | HTTP transport, pagination, retrieval, name resolution | `cache`, `validation`, `error` |
| `cache` | TTL and LRU dataset cache | none |
| `validation` | pure validators and redaction | `error` |
| `config` | settings file, environment, configuration checks | `error` |
| `setup` | the installer and the updater, the commands `setup` and `update` (the spec `agent-setup`) | `config`, `deepening`, `error`, `validation`, and the types of `mcp` |
| `error` | the error type and its text forms | none |

`validation`, `cache`, `config`, `ragflow` and `deepening` do not import `rmcp`. Their tests call
plain functions.

### Technology Stack

Rust stable, pinned in `rust-toolchain.toml`. The lowest `rust_version` among the direct
dependencies is 1.88 (`rmcp`); the owner's toolchain is 1.98.1. Tokio as the only async runtime,
because the SDK requires it. `cargo-llvm-cov` for coverage and `cargo-audit` for RustSec
advisories in CI.

CI and the release workflow build natively: one job per system on a GitHub-hosted runner of that
system, which installs the pinned toolchain and builds and tests for itself. No job cross-compiles.
The runner images are `ubuntu-22.04` for Linux while GitHub offers it (the oldest image keeps the
glibc baseline of the binary low; otherwise the oldest available), `windows-latest` and
`macos-latest` (Apple silicon). GitHub's standard Intel macOS image was retired at the end of
2025; its hosted Intel macOS runners of 2026-12-14 (`macos-26-intel`, `macos-15-intel`) are larger
runners that the owner would have to enable for the repository. Until the owner decides otherwise,
at the latest in task 6.3, the macOS x86-64 binary comes from a self-hosted Intel macOS runner on
demand (decision 16). The
Rust jobs carry the guard `github.server_url == 'https://github.com'`: the Gitea runners are Linux
only, and a job whose runner label does not exist waits forever.
## File Structure Plan

### Directory Structure

End state after cutover:

```
Cargo.toml
Cargo.lock
rust-toolchain.toml
deny.toml                     only if cargo-deny is chosen over cargo-audit
src/
  main.rs                     entry
  lib.rs                      module roots
  config.rs
  error.rs
  validation.rs
  cache.rs
  ragflow/
    mod.rs                    RagflowClient, shared HTTP client, headers, timeouts
    listing.rs                dataset and document pagination
    lookup.rs                 dataset and document name resolution
    retrieval.rs              retrieval request and document filter
  deepening/
    mod.rs                    retrieval_with_deepening, metadata
    llm.rs                    provider configuration and chat-completion client
    prompts.rs                analysis and refinement prompts with their JSON schemas
  mcp/
    mod.rs                    server information and capabilities
    tools.rs                  the eight tools and their parameter types
tests/
  fixtures/                   recorded from v0.2.1: tools/list, tool results, RAGFlow responses
  fake_ragflow.rs             fake RAGFlow with scripted pages and errors
  fake_provider.rs            fake provider endpoint with scripted answers
  parity.rs                   the 28 scenarios, by MCP session
  tools.rs                    tool list against the fixture
```

### During the move

`src/ragflow_claude_mcp/` and `tests/test_server.py` stay where they are next to the Rust files.
The Python job in CI and the uv-based release build stay until the cutover commit.

### Removed at cutover

`src/ragflow_claude_mcp/`, `tests/test_server.py`, `tests/__init__.py`, `pyproject.toml`,
`uv.lock`, `.python-version`, `.coveragerc`, `.dagger/`, `dagger.json`, `.github/workflows/bandit.yml`
(replaced by the Rust audit job), and the Python steps of `tests.yml`.

## System Flows

**A tool call.** The SDK reads the request from stdio and matches the tool by name. The handler
receives the arguments as they came and checks their JSON types first (a wrongly typed argument
is a failed call), then takes the client from the shared
state, creating it from the settings on first use. It calls into `ragflow` or `deepening` and gets
either a JSON value or a `ToolError`. A value becomes one text item of pretty-printed JSON; an
error becomes one text item by the table in Requirement 1. The SDK writes the response to stdout.

**Dataset name resolution.** Lower-case the name and look it up in the cache. On a miss, list all
datasets, which refreshes the cache, and look again. On a second miss, scan the cached names in
caching order for a substring match in either direction. If nothing matches, fail with the
not-found message and the cached names.

**A deepening pass.** Build the summary of the current chunks and ask the provider for an analysis
object. If it says no refinement is needed, stop. Otherwise build the context, ask for a refined
query, and retrieve again with the same options. Each answer must parse into the expected fields;
anything else ends the loop with the results in hand.

**The deepening levels.** Level 1 runs one pass. Level 2 runs a second pass only when the analysis
of the first re-search still finds something missing. Level 3 runs up to three passes and then
combines the chunks of every search into one result, without a provider call. All of it shares
one budget of 60 seconds per call.
## Tool Contract

Descriptions and property descriptions are those of `server.py:104-282`. Task 1.6 records the
`tools/list` output of v0.2.1 as a fixture; that fixture is the authority if this table and the
source disagree.

| Tool | Required | Optional | Calls |
|---|---|---|---|
| `ragflow_list_datasets` | none | none | `list_datasets` |
| `ragflow_list_documents` | `dataset_id` | none | `list_documents` |
| `ragflow_get_chunks` | `dataset_id`, `document_id` | `get_document_chunks` |
| `ragflow_list_sessions` | none | none | none |
| `ragflow_reset_session` | `dataset_id` | none | validate, report |
| `ragflow_retrieval` | `dataset_ids`, `query` | `document_name`, `top_k`, `similarity_threshold`, `page`, `page_size`, `deepening_level` | `retrieval_query` or `retrieval_with_deepening` |
| `ragflow_retrieval_by_name` | `dataset_names`, `query` | same as `ragflow_retrieval` | `find_datasets_by_names`, then as above |
| `ragflow_list_documents_by_name` | `dataset_name` | none | `find_dataset_by_name`, `list_documents` |

Each tool is a function with the SDK's `#[tool]` attribute. Its input schema is declared to equal
that of v0.2.1, apart from `use_rerank`, which is left out (criterion 8.24): property names,
types, descriptions, required properties and the bounds of `deepening_level` (`minimum: 0`,
`maximum: 3`), and nothing else, so no `format` and no bound that an unsigned type would add.
Task 4.1 confirms with `rmcp` 3.12.1 how a tool declares its schema by
hand (`#[schemars(with = "…")]` on the parameter type, or a schema passed to the attribute). An
argument of any JSON type reaches the handler, so that a wrongly typed one is a failed call of
Table 2 and not an SDK error (criterion 4.7): the properties of the parameter type deserialize
from any JSON value, and the handler checks the JSON type of each argument before it runs the
validators. Optional arguments are absent-or-present without a serde default, so that absence
reaches the handler, which applies Table 3 of the requirements. The integer arguments (`top_k`,
`page`, `page_size`, `deepening_level`) are 64-bit signed inside the handler, so that a negative
or too large value reaches its validator and its message.

The two session tools read a map that nothing writes, as in v0.2.1. The map exists for that
purpose only (decision 3).

## RAGFlow HTTP Contract

One `reqwest::Client` for the process: default headers `Authorization`, `Content-Type`, the two
Cloudflare headers when configured, and the user agent `RAGFlow-MCP-Server/1.0.0`; connect timeout
10 s, total timeout 30 s.

| Operation | Request | Success handling |
|---|---|---|
| datasets | `GET /api/v1/datasets?page={n}&page_size=100` | pages joined into `data`; `total` is the number of items |
| documents | `GET /api/v1/datasets/{id}/documents?page={n}&page_size=100` | pages joined into `data.docs`; `total` is the number of items |
| chunks | `GET /api/v1/datasets/{id}/documents/{id}/chunks` | returned as received |
| retrieval | `POST /api/v1/retrieval` | returned as received, plus `metadata` |

A response goes through the same four checks in every operation: status 200, else the API error
with the reason phrase; body parses as JSON, else the invalid-JSON API error; a transport error
becomes the connection error; the pagination loops add their own shape checks (criteria 3.7 to
3.12).

Pagination keeps the two loops of v0.2.1 apart, because they differ:

- Datasets read `total` from the first page and default it to 0, which stops after one page when
  `total` is absent. The loop ends after the 201st page at the latest.
- Documents read `total` from `data.total`, else the top level, and default it to unknown, which
  continues to an empty page. The loop ends after the 1001st page at the latest.
- Both keep items collected before a page ends the loop through its `code`, `data` or `docs`.

The retrieval body is built in a fixed order: `question`, `dataset_ids`, `top_k`,
`similarity_threshold`, `page`, `page_size`, then `document_ids` when a filter matched. It holds
no `rerank_id`: reranking is left out (criterion 8.24).

The document filter resolves against the first dataset. The match result is stored under
`metadata.document_filtering` whether or not a document was found.

## Reranking

Reranking is left out of this release (criterion 8.24, decision 26). Neither retrieval tool has
a `use_rerank` argument, the server reads no `RAGFLOW_DEFAULT_RERANK`, and the body of a
retrieval holds neither `rerank_id` nor `rerank_candidates_count`. A call that still sends
`use_rerank` runs a retrieval without reranking.

Why: reranking runs inside RAGFlow, which calls a rerank model that is configured there. On the
owner's instance that configuration does not work. Task 1.6 ran on 2026-12-15: RAGFlow answers
a reranked retrieval with HTTP 200, `code` 100 and the message
`UnsupportedProtocol("Request URL is missing an 'http://' or 'https://' protocol.")`, so the
base URL stored for the rerank model has no scheme. The owner reported that reranking needs a
model configuration in RAGFlow that is buggy. The release and the model list were not readable
with the API key, so no other rerank model was tried.

What stays of the work on it:

- **Reports.** A `code` other than 0 in a retrieval or chunk response fails the call with the
  message of RAGFlow (criterion 6.9).
- **Fixtures.** The failed reranked response of the owner's instance stays as
  `tests/fixtures/ragflow/retrieval_rerank_failed.json`, and the recorded calls of v0.2.1 that
  ask for reranking stay in `tests/fixtures/v0.2.1/`, each with the difference of criterion
  8.24. The tests use them to check that such an answer is a failed call and that the body of
  a retrieval never holds `rerank_id` or `rerank_candidates_count`.

What is withdrawn: criteria 6.10 to 6.14, 8.11 and 8.12, and decisions 10, 12 and 13. Their
texts stay where they are, marked as withdrawn. Reranking is taken up again when the rerank
model configuration of RAGFlow works on the owner's instance: the rules come back as they were
written, the client code of task 2.7 is in the history of `main` (commit `3679d59`), and
criterion 10.10 returns as it was.

## Name Resolution and Cache

The cache maps a lower-cased dataset name to an ID. It is a hash map with an insertion-ordered
key list for the fuzzy scan and an access-order list for eviction. Time comes from
`tokio::time::Instant`, so tests can pause and advance it. Limits: 500 entries, TTL 30 minutes,
cleanup of expired entries at most every 5 minutes. A refresh sets each name it received and
removes nothing.

Document matching lists the documents, keeps those whose lower-cased name contains the requested
lower-cased name or is contained by it, scores them by Table 6 of the requirements, and sorts by
score and then by `update_time`, highest first. `update_time` is a number in RAGFlow's reference,
so the comparison is numeric for two numbers and lexicographic for two texts; a missing value
sorts last. The sort is stable.

## Components and Interfaces

Names below are proposals. The responsibilities and the rules are the contract.

### config

```
trait SettingsSource { fn env(&self, key: &str) -> Option<String>; fn file_path(&self) -> PathBuf }
fn load_settings(source: &dyn SettingsSource) -> Result<Settings, ToolError>

struct Settings {
    base_url: String, api_key: SecretString,
    cf_access: Option<(String, String)>, deepening: Option<ProviderConfig>,
}
```

The trait keeps process environment and working directory out of the tests. A set but empty
variable returns `Some("")` and overrides the file. Checks run in the order of criterion 2.10.

### error

```
enum ToolError {
    Validation(String), DatasetNotFound { name: String, available: Vec<String> },
    Api(String), Connection(String), Configuration(String), Other(String),
}
impl ToolError { fn tool_text(&self) -> String }        // Table 2 of the requirements
```

### validation

One pure function per row of Table 5, each returning the cleaned value or a `Validation` error
with the exact message. `redact(&str) -> String` for log text.

### cache

`DatasetCache` with `get_dataset_id`, `set_datasets`, `get_all_names` (unexpired names, in caching
order), `clear` and `stats`. Interior mutability, shared behind an `Arc`.

### ragflow

```
struct RagflowClient { http: reqwest::Client, base_url: String, cache: Arc<DatasetCache> }
struct RetrievalRequest { dataset_ids, query, top_k, similarity_threshold, page, page_size,
                          document_name: Option<String> }
```

Methods: `list_datasets`, `list_documents`, `get_document_chunks`, `retrieval_query`,
`find_dataset_by_name`, `find_datasets_by_names`, `find_document_by_name`. Results are
`serde_json::Value`; the document match result is a small typed struct that serializes to the
shape of criterion 5.11.

### deepening

```
trait Provider { async fn complete_json(&self, prompt: &Prompt) -> Result<Value, ProviderError> }
async fn retrieval_with_deepening(client: &RagflowClient, provider: &dyn Provider,
                                  request: &RetrievalRequest, level: u8) -> Result<Value, ToolError>
fn combine_searches(responses: &[Value], page_size: u64) -> Value
```

- `llm.rs`: `ProviderConfig` from Table 7 of the requirements: endpoint, key, extra headers, the
  model name rule of criterion 7.13, `PROVIDER` compared ignoring case. The calls go through
  `async-openai` on the shared HTTP client: one chat-completion request per call, with the field
  list and a JSON schema as the system prompt, `ResponseFormat::JsonSchema` set to that schema,
  and the inputs as the user message. The library repeats a call that answers 429 or 5xx, or
  whose connection cannot be made, up to three times (criterion 8.29). If a provider rejects the
  format, the call is repeated once with the JSON instructions in the prompt only; that fallback
  is built only if the live check of the release fails (decision 34). The configuration is read
  when deepening first needs it, kept
  after a success and read again after a failure (criterion 7.18). `Provider` is the seam: the
  production type talks to the provider's endpoint, and the tests run that same type against the
  fake provider on localhost, so that headers, model name and parsing are exercised. The crate is
  the owner's choice (decision 11); replacing it with `reqwest` changes this module only.
- `prompts.rs`: two prompts. Analysis takes original query, result summary and result count and
  returns `missing_aspects`, `ambiguous_terms`, `result_quality`, `refinement_needed`.
  Refinement takes original query, missing aspects, context and pass number and returns
  `refined_query`, `refinement_reasoning`, `expected_improvement`. The field names and their
  descriptions come from the DSPy signatures (`dspy/deepening.py:14-50`). From the second pass on,
  the refinement is told that the missing aspects are what the previous search left open.
- `mod.rs`: the loop of criteria 7.3 and 7.9 to 7.12 with the pass limits of Table 8: one pass at
  level 1, two at level 2, three at level 3. Every retrieval runs with a deadline: the start of
  the first retrieval plus 60 seconds. A model call or a re-search still running at the deadline
  is cancelled, and nothing new starts after it. A provider that is not configured, or an invalid
  provider configuration, returns `retrieval_query` directly. The function never fails because of
  the provider or of a later search; it fails only when the first retrieval fails.
- `combine_searches`: the combined result of level 3 (criterion 7.17), a pure function over the
  responses of the searches that succeeded, in their order. It runs without a provider call, also
  when the budget ended deepening early. The merge role of DSPy is not ported (decision 7).

Cost per call, at most: level 1 makes two provider calls and two searches, level 2 four and
three, level 3 six and four. With the model calls and searches of a pass running one after the
other, level 3 often ends by the budget on a slow provider; the result is then the combined
result of the searches that ran.

### mcp

`RagflowMcp` implements the SDK's server handler: `get_info` returns the name, the crate version
from `CARGO_PKG_VERSION`, and the tools and logging capabilities. `tools.rs` holds the eight
functions and their parameter types. Shared state is an `Arc` holding the settings source, a
mutex-protected slot for the client and the session map. Handlers are thin: validate, call the
client, serialize, or map the error to text. No handler returns an SDK error for a failure that
v0.2.1 reports as text.

### main

Install a `tracing` subscriber writing to stderr with `RUST_LOG` as the level source and INFO as
the default. Create the shared state. Start the server on the stdio transport and wait for either
its end or an interrupt signal. On interrupt, log `Server shutdown requested`.

## Error Handling

| Where | Failure | Result |
|---|---|---|
| transport | status not 200 | `Api("RAGFlow API error: {reason}")` |
| transport | body not JSON | `Api("Invalid JSON response from RAGFlow API")` |
| transport | connect, send or receive fails, timeout | `Connection("Failed to connect to RAGFlow API: {detail}")` |
| listing | page ends the loop by `code`, `data`, `docs` | log at ERROR, return what was collected |
| listing | response not an object | `Api("Invalid response format from {datasets|documents} API")` |
| retrieval | response not an object | `Api("Invalid response format from RAGFlow API")` |
| name lookup | no match | `DatasetNotFound { name, available }` |
| document filter | listing raised | the same error; listing reported a code | `error` status, no filter |
| deepening | provider not configured or misconfigured | log, standard retrieval, no metadata |
| deepening | a call fails, hits the deadline or does not parse; a refined query fails validation; a re-search fails; the budget ends | log, end the loop, the result of the last search that succeeded (level 3: the combined result) with the log so far |
| name lookup | the listing of the second step fails | log at ERROR, go on to the fuzzy match |
| first tool call | configuration check fails | `Configuration(message)`, retried on the next call |
| retrieval, chunks | response `code` other than 0 | `Api("RAGFlow returned code {code}: {message}")` |
| any tool | any other error | `Other(message)` with the message passed through redaction |

Error detail strings are passed through `redact` before they are logged or returned.

## Logging

`tracing` with the fmt layer to stderr. Levels follow v0.2.1 where it matters: validation and
not-found at WARN, API and configuration failures at ERROR. The exact wording of log lines is
not part of parity. Startup writes nothing except through the subscriber.

## Testing Strategy

| Layer | What | How |
|---|---|---|
| Unit | validators (boundaries of every rule), redaction, match scoring and order, cache expiry and eviction, settings resolution, error text | plain `#[test]` and `#[tokio::test]`; paused time for the cache; an in-memory settings source |
| HTTP | paths, query strings, body order, headers, pagination stops, status and JSON errors | `RagflowClient` against the fake RAGFlow on localhost |
| Deepening | both passes, early stop, failure in a pass, unconfigured and misconfigured provider, metadata | real loop, fake provider, the documented RAGFlow response shape |
| MCP | `initialize`, `tools/list` against the fixture, every tool through `tools/call`, error text | in-process session over an in-memory duplex transport |
| End to end | the binary starts, answers `initialize` and `tools/list`, exits 0 on end of stdin | spawn the built binary in an integration test |

The fake RAGFlow is a small HTTP server on an ephemeral port with scripted responses per path and
page, a record of the requests it received, and switches for a non-200 status, an invalid body,
a `code` other than 0 and a closed connection. A first version of it was written to test the
diagnosis script offline.

Fixtures have two sources. The RAGFlow responses come from the capture of the owner's instance
(task 1.6), with text replaced, next to the shapes documented for v1.x. The tool list and the
text of each tool for those responses come from v0.2.1 (task 1.7), recorded by a script that
drives the Python server in-process.

No test opens a connection to anything but localhost. CI runs the suite on three systems.

## Security Considerations

- Secrets live in the settings type and in the header map of the HTTP client. They are never put
  in a log line, an error message or a tool result; every dynamic string passes `redact`.
- The RAGFlow key and provider keys go to different clients with disjoint default headers.
- `config.json` stays ignored by Git. The README keeps its warning.
- Supply chain: `Cargo.lock` is committed and CI builds with `--locked`. `cargo audit` runs on
  every change and weekly. `rmcp` is used without its `chrono` feature (RUSTSEC-2026-0543).
- Cloudflare secrets travel only in headers to the RAGFlow host.
- The ID rule (`^[A-Za-z0-9_-]+$`) keeps dataset and document IDs from altering URL paths.

## Performance

No target is set. The binary is expected to start in milliseconds where the Python server imports
DSPy and LiteLLM first; a startup measurement belongs in the live checks, not in a requirement.
Measured on 2026-12-08: v0.2.1 answers `initialize` after about 2.0 seconds, nearly all of it
importing its dependencies, and a tool call costs 1 to 8 milliseconds besides the network; the
server's own code is about 0.4 percent of a run of 780 tool calls. The connection pool, timeouts
and the 30-second total timeout keep a tool call bounded. Deepening has one budget of 60 seconds
per call, which keeps a deepened call inside the timeouts of the common MCP clients.

## Migration Strategy

Everything lands on `main`, each commit green for both suites.

0. **Diagnose.** The read-only run against the owner's RAGFlow (task 1.6): confirm the cause of
   the rerank failure, capture real responses, and establish the rerank request rules of that
   release. It can run before any code is written, and its result may adjust criteria 6.12 and
   6.13. It decides between a correction in RAGFlow by the owner and direct reranking through an
   addendum (decision 13), and its success is the release gate.
1. **Scaffold.** Crate, toolchain, lockfile, the MIT license file and the CI matrix on GitHub
   (Linux, Windows, macOS) next to the Python jobs. Python untouched.
2. **Port.** `error`, `validation`, `cache`, `config`, then `ragflow`, then `deepening`, then
   `mcp` and `main`. Fixtures are recorded early so each layer is tested against v0.2.1 as it
   lands.
3. **Evidence.** The 28 scenarios, the tool list fixture, the differential test, the three-system
   matrix.
4. **Release path.** The release workflow gains three native build jobs (Linux x86-64, Windows
   x86-64, macOS arm64) and the on-demand job for macOS x86-64, on GitHub. Wheel and sdist stay
   until the next step, for GitHub and Gitea as today.
5. **Cutover.** One commit removes the Python implementation and its tooling and rewrites the
   install documentation. From here the release workflow publishes binaries only. With the Python
   jobs go the Gitea release step and the `github.server_url` guards; nothing runs on Gitea from here.
6. **Release.** Tag from the validated commit. Live checks against the published binary.

Rollback after step 5 is a revert of that commit; `v0.2.1` stays installable from its tag.

## Requirements Traceability

| Requirement | Design section | Tasks |
|---|---|---|
| 1 MCP tool surface | Tool Contract, Components: mcp, main | 1.2, 2.2, 2.3, 2.6, 4.1, 4.2, 4.3, 4.4, 4.5 |
| 2 Configuration | Components: config | 1.4, 2.1, 2.8, 4.3 |
| 3 RAGFlow HTTP client | RAGFlow HTTP Contract | 2.1, 2.2, 2.3 |
| 4 Input validation | Components: validation | 1.3, 4.2, 4.5 |
| 5 Name resolution and cache | Name Resolution and Cache | 1.5, 2.2, 2.4, 2.5, 4.2 |
| 6 Retrieval | RAGFlow HTTP Contract, Reranking | 2.6, 2.7, 2.8, 4.2, 4.5, 6.5 |
| 7 Query deepening | Components: deepening | 3.1, 3.2, 3.3, 3.4, 6.5 |
| 8 Approved behavior changes | Decisions | 5.3, 6.1 |
| 9 Process, logging, shutdown | Components: main, Logging | 1.2, 4.4 |
| 10 Test parity and evidence | Testing Strategy | 1.6, 1.7, 1.8, 4.1, 4.5, 5.1, 5.2, 5.4, 6.5 |
| 11 Build and CI | Technology Stack, Migration | 1.1, 5.4 |
| 12 Release | Migration steps 4 and 6, Live Checks | 6.3, 6.4, 6.5 |
| 13 Cutover and documentation | Migration steps 5 and 6 | 6.1, 6.2, 6.4 |

The Tasks column is derived from the `_Requirements:` lines of `tasks.md`; every criterion has at
least one task.

## Decisions

The owner took decisions 1 to 19 on 2026-12-08, after the assessment of the spec, decisions
20 to 23 on 2026-12-14, in a menu on the differences that tasks 1.4 and 2.1 to 2.3 had found
without a rule, decision 24 the same day, in a menu on the difference that task 2.5 had
found, decision 25 the same day, in a menu on the two differences that task 2.6 had found,
and decision 26 on 2026-12-15, in a menu after the live run of task 1.6, and decisions 27 to 34
the same day, in a menu on the seven differences that tasks 3.1 to 3.3 had found and on the
live check of the response format. The last column keeps the alternative each decision had,
for the record.

| # | Decision | Decided | Alternative considered |
|---|---|---|---|
| 1 | Deepening: port and make it work, or drop it | Port it, with three designed levels (Table 8 of the requirements) | Drop it: remove Requirement 7 and 8.1, tasks group 3 and the provider settings; `deepening_level` stays in the schema as an accepted no-op |
| 2 | Version of the first Rust release | `0.3.0` | Another version number |
| 3 | Keep the two inert session tools | Keep | Remove two tools; Requirement 1.1 changes; the README tool table loses two rows |
| 4 | Mark failed tool calls with the MCP error flag | No, keep v0.2.1 text | Add `isError: true` to the results of Table 2 |
| 5 | Shell scripts | Leave untouched | Deletion in a separate commit; a port to a subcommand is a new spec |
| 6 | CodeQL configuration | The advanced workflow only: `python` until cutover, `rust`; default setup off for both | Default setup by repository setting, which does not scan Rust as far as known |
| 7 | Merge call of deepening | Drop the provider call; the combined result of level 3 is built without it | A third prompt and a `merge_info` key under `metadata.deepening` |
| 8 | License and crates.io | MIT: a `LICENSE` file and the `license` field. Publishing to crates.io stays out of scope | No license |
| 9 | Gitea releases | Superseded by decision 17: nothing on Gitea from cutover on | Keep the Gitea branch of the release workflow |
| 10 | Reranking fails on the RAGFlow side: report it, or retry without reranking | Report it (criterion 6.14). The owner's answer: reranking needs a fix, so the cause is removed before the release (criterion 10.10). Superseded for this release by decision 26 | Retry once without `rerank_id` and add `metadata.rerank` with the reason |
| 11 | Crate for the provider calls | `async-openai`, chat-completion only, 10 packages | `reqwest` with no added crate: about 40 lines of types in `deepening/llm.rs` |
| 12 | Correct the rerank model's base URL in RAGFlow | The owner, in RAGFlow's model settings, when task 1.6 confirms the cause; the release waits for it. Superseded for this release by decision 26 | Reranking keeps failing on that instance; the server reports the cause |
| 13 | Call a rerank provider directly if RAGFlow's reranking stays broken | Yes, if needed: an addendum to this spec, approved before task 2.7, when task 1.6 shows that RAGFlow's reranking cannot be made to work on the instance. Not used: decision 26 leaves reranking out instead | A separate spec |
| 14 | A wrongly typed argument: text or protocol error | A failed call with `Validation Error: {message}`; never a protocol error (criterion 4.7) | The SDK's protocol error, which criterion 1.8 forbids |
| 15 | Proxies and trust store of the HTTP client | Proxies disabled and the trust store of the operating system, as in v0.2.1 (criterion 3.14) | Honor proxy settings; bundled root certificates |
| 16 | Binary for macOS x86-64 | Built natively on demand on a self-hosted Intel macOS runner (criterion 12.3) | Cross-build on the Apple-silicon runner; or Apple silicon only |
| 17 | Rust jobs on Gitea | None. Gitea runs the Python workflows until cutover and nothing after (criteria 11.4, 12.7, 13.7) | The three-system matrix on Gitea runners of all three systems |
| 18 | Time budget of deepening | 60 seconds per call (criterion 7.15) | 120 seconds per provider call |
| 19 | The three levels of deepening | Designed in Table 8: basic refinement, gap analysis, full optimization | One pass repeated `deepening_level` times, as v0.2.1 intended |
| 20 | A missing required argument: the SDK's error, the text of v0.2.1 or the validator's message | The validator's message as a failed call (criteria 4.8 and 8.19) | The Rust SDK's own answer, a new difference; or v0.2.1's `Input validation error: '{argument}' is a required property`, word for word |
| 21 | `deepening_level` outside 0 to 3 | Criterion 4.6 as a client sees it; the schema leaves the range open (criterion 8.20) | `minimum` and `maximum` in the schema, so the SDK rejects first as v0.2.1 does; amends criterion 4.6 |
| 22 | Differences that tasks 1.4, 2.1, 2.2 and 2.3 found in v0.2.1 | Kept as built; Requirement 8 lists them (criteria 8.14 to 8.18) | Match v0.2.1 in each case, or leave the difference open |
| 23 | Dataset cache of the client | One cache per client; the server has one client (task 4.3) | A constructor that takes a shared cache |
| 24 | Two matches of equal score with arrays as `update_time` | `error` with no match, as criterion 5.10 says (criterion 8.21) | Order two arrays as Python does, as v0.2.1 does; or leave the difference open |
| 25 | The two differences that task 2.6 found in v0.2.1: a best match whose `id` is missing or not text, and an answer whose `metadata` is not an object | Fail the call before a request with a clear text (criterion 8.22); keep the port's text (criterion 8.23) | Send the request with the ID as the listing reported it, as the port did, or fail with the text of a Python type error, as v0.2.1 does; and for `metadata`, the text of v0.2.1, `Retrieval query failed: {Python type error}` |
| 26 | Reranking, after the live run of task 1.6 showed that the rerank model configuration of RAGFlow does not work on the owner's instance | Leave it out of this release entirely (criterion 8.24): no `use_rerank` in either retrieval tool, no `RAGFLOW_DEFAULT_RERANK`, no `rerank_id`; taken up again when that configuration works. Criteria 6.10 to 6.14 and 8.11 and 8.12 are withdrawn, and criterion 10.10 is changed with them | Keep `use_rerank` in the tool schemas and refuse it before a request; keep the code of task 2.7 and drop only the release gate; or leave reranking out for good |
| 27 | A provider key, site URL or site name with a character that cannot go into a request header (task 3.1) | An invalid provider configuration with a message that names the setting, then a standard retrieval (criterion 8.25) | Build the client and let each provider call fail with the error of the library, as v0.2.1 does; or fail the whole call with `Configuration Error: ...` |
| 28 | Proxy settings of the process for the provider client (task 3.1) | Ignored, as for the client of RAGFlow (criterion 8.26) | Honour them for the provider client only; or for both clients, which changes criterion 3.14 |
| 29 | The text of a failed provider call in the log (task 3.1) | The text of the error of `async-openai` (criterion 8.27) | Rewrite it into the wording that v0.2.1 logs |
| 30 | A chunk that is not an object, or whose content is not text (task 3.2) | No content: the pass goes on with the other chunks (criterion 8.28) | Raise, as v0.2.1 does, so that the deepening fails and a second standard retrieval answers |
| 31 | A provider call that fails (task 3.3) | The library repeats it: up to three times for 429, 5xx and a connection that cannot be made, under the deadline of the call; a repeated call counts as one call (criterion 8.29) | One request per call, as built; two repeats with a retry policy of our own, the owner's first choice on a wrong figure for v0.2.1; or as many as v0.2.1 sends: seven or four, a wrong key included |
| 32 | An answer of the last search whose `metadata` is not an object (task 3.3) | Fail the call, as built (criterion 8.30) | A second standard retrieval without a report, as v0.2.1 answers; or replace the `metadata` with an object |
| 33 | A refined query that fails the validation of a query (task 3.3) | Left out of `queries_used`: the list says what RAGFlow was asked, and `searches_run` is its length (criterion 8.31) | List it from the moment it is given, before its search is sent, as v0.2.1 does |
| 34 | Who runs the live check that the model of the owner accepts a JSON schema in `response_format` | The owner, with the release binary once task 4.4 exists; the fallback that repeats a call once without the format is built only if that check fails | An agent runs it with a key that the owner puts into the environment of the shell; or the fallback is built now |
| 35 | A request other than `ping` before `initialize` (task 4.4) | The SDK answers it with invalid parameters and the server goes on serving, as built (criterion 8.32) | Exit with code 1, as v0.2.1 does |
| 36 | A read of stdin that fails (task 4.4) | Log it at ERROR and end the stream as its end does, so the server exits with code 0, as built (criterion 8.33) | Exit with code 1, as v0.2.1 does |
| 37 | CodeQL configuration (task 5.4) | The default setup of the repository scans `rust` and `actions`, and no custom CodeQL workflow is kept (criterion 11.7); decided in a menu on 2026-12-16 | The advanced workflow only and the default setup off (decision 6, replaced) |
| 38 | Arguments of the binary (task 2.1 of the spec `agent-setup`) | Without an argument the binary serves on stdio as before; `--version` and `--help` print and exit with code 0; any other argument prints one line on stderr and exits with code 2, without starting the server. `setup` and `update` join the commands as that spec builds them (its Requirement 12) | A binary without arguments, as 0.3.0 is; a server that ignores an argument it does not know |

Decision 1 deserved the most thought for deepening. In v0.2.1 it has never sent a query to a
provider, because it fails first. From this release on, the query and up to 300 characters of five
retrieved passages go to OpenAI or OpenRouter: two provider calls at level 1, at most six at level
3, within 60 seconds.

Decision 10 carries that lesson over to what was the owner's first priority. Retrying without
reranking would return results on an instance where reranking is broken, and only a caller who
reads metadata would know. The owner's answer on 2026-12-08 went further: reranking needs a fix,
not only a report. Criterion 10.10 made a working reranked retrieval on the owner's instance the
release gate, and decision 13 turned a provider called directly from a separate spec into an
addendum of this one, should the live run show that the instance cannot be fixed.

Decision 26 ends that for this release. The live run of task 1.6 found the cause in the
configuration of the instance: RAGFlow answers a reranked retrieval with `code` 100 and the
message of a request URL without protocol, so the base URL stored for the rerank model has no
scheme. The owner reported that reranking needs a model configuration in RAGFlow that is buggy
there, and leaves reranking out entirely until that configuration works, rather than correct it
now or add direct reranking. Criterion 10.10 no longer gates the release; it returns as it was
when reranking is taken up again.

Decision 31 corrects a figure. The note of task 3.3 says that v0.2.1 repeats a failed provider
call twice, which is what LiteLLM does by default. DSPy 3.3.0 hands LiteLLM `num_retries=3`,
so a count against a local server shows seven requests for a call that answers 429 or 5xx, or
whose connection closes, with a model string that does not start with `openrouter/`, and four
requests for every failure, a wrong key included, with one that does (`research.md`, section 8).
The owner first chose two repeats on the wrong figure, then the repeat of the library: three,
for the failures that can pass, under the deadline of the call.

Decisions 16 and 17 rest on two facts about the runners. GitHub's standard Intel macOS image is
retired; decision 16 was taken on 2026-12-08 under the assumption that no hosted Intel macOS
runner exists at all, which the runner list of 2026-12-14 corrects (larger runners, to be enabled
by the owner). The owner may switch decision 16 to a hosted `macos-26-intel` runner, at the latest
when task 6.3 is implemented. The Gitea runners are Linux only, where a job whose runner label
does not exist waits forever.

## Live Checks

Run against the published binary, by the owner. These cannot be automated.

1. A retrieval without reranking, run first with a binary built from the validated commit,
   before the tag: it answers with `code` 0 and chunks. Reranking is left out (decision 26), so
   no reranked retrieval is checked.
2. Claude Desktop starts the binary from the release download on a machine without Rust and
   without Python. `ragflow_list_datasets` returns the names of the real instance.
3. `ragflow_retrieval_by_name` with a question whose answer is known returns a passage that
   matches its source document. `similarity_threshold: 0` returns more results than `0.2`.
4. `document_name` selects the intended document; `metadata.document_filtering` shows the match.
5. Deepening with the real provider, once per level. Level 1: `metadata.deepening` is present,
   `queries_used` holds the original query and one refined query, `refinement_log` is not empty
   and `merged` is false. Level 2: at most two passes, and the second pass runs only when the
   analysis still reports missing aspects. Level 3: `merged` is true and the result holds chunks
   found by more than one query. Check the model name rule of criterion 7.13 for the provider in
   use, the time of each call against the budget of 60 seconds, and the cost. The owner runs it
   with the release binary once task 4.4 exists (decision 34). A provider that rejects the JSON
   schema in `response_format` means that the fallback is built before the release.
   Run on 2026-12-16 at the owner's request, with a binary built from `e458cb4`: passed at
   levels 1, 2 and 3 against the provider of the owner, so the fallback is not built. Not
   measured: the cost and the model name on the wire. Task 6.5 repeats this check once
   against the published binary.
6. Behind Cloudflare Access: a request with both headers succeeds; removing one gives 403.
7. Codex CLI and Antigravity CLI connect with the same binary.
8. Startup time to the `initialize` answer, noted in the release notes.
9. The on-demand job for macOS x86-64, run once on the self-hosted Intel macOS runner: the release
   gains a fourth archive with a matching checksum line, and the binary starts on that Mac.
