# Research: rust-rewrite

Feature `rust-rewrite`. Discovery scope: port of an existing working system. The product behavior
does not change except for the fixes listed in Requirement 8 of `requirements.md`.
Researched 2026-12-07 against `main` at `ed6c753` (release `v0.2.1`).

## Summary

- The project is one local stdio MCP server: 2,346 lines of Python, eight tools over the RAGFlow
  REST API, and an optional LLM query-refinement loop. 650 lines of tests mock every HTTP call.
- The owner's first priority is reranking, which is "sort of broken" (2026-12-07). The failure is
  produced inside RAGFlow and reaches the client as an ordinary-looking result. Section 2.6 gives
  the evidence and the probable cause. The owner's live server will confirm it.
- Only one part needs a new design: the refinement loop, which runs on DSPy (a Python framework).
  It is built on a small chat-completion crate, not on a DSPy counterpart (section 4).
- The baseline has four defects that a literal port would copy. The largest: query deepening has
  never run against the response RAGFlow documents. All four are confirmed at runtime below.
- RAGFlow itself has moved. Releases up to v0.25 have the Python SDK layout, v0.26 and v0.27 a
  different one, and v1.0 and v1.1 are a Go service. Response shapes differ between them, so
  fixtures are captured from the owner's instance.
- The official Rust SDK `rmcp` 3.12.1 fits and can be used without the unmaintained `chrono`.

## 1 Baseline

| File | Lines | Role |
|---|---|---|
| `src/ragflow_claude_mcp/server.py` | 480 | tool list, dispatcher, config load, lazy client, stdio entry |
| `src/ragflow_claude_mcp/client/ragflow.py` | 680 | RAGFlow HTTP client, pagination, name lookup, DSPy setup |
| `src/ragflow_claude_mcp/common/validation.py` | 317 | eleven validators and `redact_sensitive_data` |
| `src/ragflow_claude_mcp/common/cache.py` | 220 | `TTLCache` and `DatasetCache` |
| `src/ragflow_claude_mcp/dspy/deepening.py` | 318 | analyze, refine and merge signatures and the loop |
| `src/ragflow_claude_mcp/common/exceptions.py` | 67 | nine exception classes |
| `src/ragflow_claude_mcp/common/logging_config.py` | 152 | never called (section 2.5) |
| `__init__.py` files, shims, `flags.py` | 112 | exports, `DSPY_AVAILABLE` |
| `tests/test_server.py` | 650 | 28 tests |

Measured 2026-12-07 with `uv run --locked pytest`: Python 3.12.10, 28 passed in 2.58 s.
`CHANGELOG.md` records 49 % coverage. No test opens a socket; each one patches `_make_request`.
The changelog also states that the live RAGFlow and LLM integrations were never verified.

Also in the repository, outside the Python package:

- Three `curl` + `jq` scripts at the root (`search_ragflow.sh`, `deeper_search_ragflow.sh`,
  `deeper_search_reranked_ragflow.sh`, 815 lines) with byte-identical copies under
  `scripts/legacy/`. They read `config.json` next to themselves. Neither README, CONTRIBUTING nor
  the package refers to them. The reranked variant exists to print a known reranking error.
- A Dagger module written against the Python SDK (`.dagger/`, `dagger.json`). The release
  workflow stopped using it in v0.2.1.
- CI: pytest with coverage and a coverage comment, Bandit, an advanced CodeQL workflow that is
  disabled at GitHub while default CodeQL setup is active, TruffleHog, Dependabot (`uv` and
  `github-actions`, routine version pull requests disabled), and a release workflow that builds a
  wheel and an sdist on a `v*` tag for GitHub and Gitea. Every job runs on `ubuntu-latest`, on
  GitHub and on the Gitea instance (the Gitea steps are guarded by `github.server_url`); the Gitea
  runners are Linux.

## 2 Findings in the baseline

### 2.1 Defects confirmed at runtime

Probes ran against the installed package (`uv run --locked python`, 2026-12-07). None used the
network.

| # | Probe | Result |
|---|---|---|
| 1 | Query deepening with the documented RAGFlow retrieval response | `KeyError: slice(None, 5, None)` before any LLM module runs |
| 2 | `similarity_threshold=0.0` | request body carries `0.2` |
| 3 | query `"<>"` | validated query is `""` and is sent |
| 4 | deepening with a refined search (list-shaped `data`) | three LLM modules run; the third one's output is not returned |

**1. Deepening never reaches a provider call.** RAGFlow's API reference documents the retrieval
response as `data: { chunks: [...], doc_aggs: [...], total }`, an object. The summary builder
slices `data` as a list (`dspy/deepening.py:73` and `:96`), which raises on an object. The call is
outside the loop's `try`, so `retrieval_with_deepening` catches it in its fallback
(`client/ragflow.py:367-370`), logs "DSPy query deepening failed" and returns plain retrieval.
The tests did not catch this because they mock `deepen_search` entirely. This repository's own
shell scripts and test fixture already use the object shape. Not checked against a live instance.
Consequence for the port: reading chunks from `data.chunks` makes deepening work for the first
time, which turns on provider calls, their cost and their data flow.

**2. The lowest threshold is unreachable.** `validate_similarity_threshold(x) or 0.2`
(`client/ragflow.py:176`) treats 0.0 as missing. The tool schema advertises 0.0 to 1.0 and the
README says to lower the threshold for more results.

**3. An empty question can be sent.** `validate_query` checks the length before it removes the
characters `< > & " '` and backtick (`common/validation.py:117-133`).

**4. A paid call whose output is discarded.** When more than one search ran, a "merge" module is
asked for a strategy. The result goes into `merge_info`, and `retrieval_with_deepening` copies only
five keys into `metadata.deepening` (`client/ragflow.py:353-359`). The caller never sees it.
README documents that the last result set is returned, not a merged one.

### 2.2 Behaviors to carry over exactly

- `ragflow_list_sessions` and `ragflow_reset_session` are inert. Nothing writes
  `active_sessions`, so the first always returns `{}` and the second always answers
  "No active session found".
- Reranking is enabled only by the JSON value `true`. `1` and `"yes"` leave it off
  (`server.py:316`).
- Dataset listing takes `total` from the first page. A missing `total` counts as 0 and stops the
  listing after that page. Document listing is the opposite: a missing `total` is unknown and the
  listing continues to an empty page. The reference's document example has no `total` at all
  (`data.total_datasets`), so in practice documents are listed until an empty page.
- A listing page whose `code` is not 0 ends the loop without an error; the caller gets what was
  collected so far.
- A dataset listing with no valid name-to-ID pair leaves the cache unchanged. A refresh adds and
  overwrites entries and never deletes stale ones; they leave by TTL.
- The fuzzy dataset match returns the first cached name that contains the query or is contained
  by it, in caching order.
- Not-found errors print the available names as a Python list, for example `['Finance', 'Legal']`.
- `update_time` on a document is an epoch-millisecond number in the reference, not a date string.
  The match sort compares it as given: numbers numerically. When two matches of equal score hold
  values that Python cannot order together (a number next to text, or next to a missing value),
  the sort raises and the status becomes `error`.
- An environment variable that is set to an empty string overrides the file value and makes the
  setting empty.
- Provider settings are read on the first deepening call that needs them, and again on each later
  deepening call until the configuration succeeds; once it has succeeded they are never read
  again (corrected 2026-12-08). The README tells users to restart after changing configuration.

### 2.3 RAGFlow reference, checked 2026-12-07

Source: `infiniflow/ragflow`, `docs/references/http_api_reference.md` on `main`.

| Endpoint | Documented success shape |
|---|---|
| `POST /api/v1/retrieval` | `{code, data: {chunks: [{content, document_id, document_keyword, id, similarity, ...}], doc_aggs, total}}` |
| `GET /api/v1/datasets` | `{code, data: [dataset], total}` |
| `GET /api/v1/datasets/{id}/documents` | `{code, data: {docs: [{id, name, size, create_time, update_time, ...}], total_datasets}}` |
| `GET /api/v1/datasets/{id}/documents/{id}/chunks` | `{code, data: {chunks, doc, total}}` |

The reference marks the request field `top_k` as deprecated in favor of `knn_top_k`. The server
sends `top_k`, as v0.2.1 does. Whether that matters depends on the RAGFlow version in use.

On `main` the service is written in Go (v1.1.0). The retrieval endpoint of the last Python
layout, read at tag `v0.27.3` (`api/apps/restful_apis/chunk_api.py`), confirms the shape from
code. The result is `{"total", "chunks", "doc_aggs"}`, with `doc_aggs` an object there. The chunk
keys are renamed on the way out: `content_with_weight` becomes `content`, `doc_id` becomes
`document_id`, and so on.

### 2.4 What the 28 tests do not cover

There is no test for any validator, document name matching, retrieval defaults, the reranking
rule, the document filter, document pagination, the MCP dispatcher and its error text, redaction,
the stdio lifecycle, or the refinement loop itself. The ported suite proves parity for about a
third of the behavior in `requirements.md`; the rest needs new tests. Section 5 maps all 28.

### 2.5 Dead code

`common/logging_config.py` is imported by `common/__init__.py`, and none of its functions is
called; the server uses `logging.basicConfig`. `RAGFlowMCPServer.upload_documents` is a stub with
no caller and no tool. Neither is ported.

### 2.6 Reranking: what the source shows

The README records `UnsupportedProtocol: Request URL is missing an 'http://' or 'https://'
protocol` when reranking is on, and the server code treats reranking as broken upstream. Read in
RAGFlow's source on 2026-12-07:

- RAGFlow returns application errors with HTTP 200 and a `code` other than 0. The retrieval
  endpoint wraps any exception from the search in `server_error_response`, which puts `repr(e)`
  into `message` (`api/apps/sdk/doc.py` up to v0.25, `api/apps/restful_apis/chunk_api.py` from
  v0.26).
- v0.2.1 checks `code` only when listing datasets and documents. A retrieval error body goes to
  the client as if it were a result (`client/ragflow.py:214-225`).
- `rerank_id` must name a rerank model configured for the tenant. The endpoint resolves it and
  runs it inside the search. Nothing is checked before the search starts.
- That error text is raised by HTTP clients such as httpx and aiohttp. Among RAGFlow's rerank
  connectors, only the ones built on a provider SDK use such a client. The others call
  `requests`, whose message for a URL without a scheme is different. `CoHereRerank` serves the
  Cohere and VLLM factories and calls the Cohere SDK, which uses httpx.
- RAGFlow stores a model's base URL as typed. `add_llm` takes `api_base` from the request with no
  check for a scheme (`api/apps/llm_app.py`, v0.19.1 to v0.25.1).

Probable cause: a rerank model added under the Cohere or VLLM factory with a base URL that has no
`http://` or `https://`. v0.2.1's default `rerank-multilingual-v3.0` is Cohere's model ID. The
fix for that cause is in RAGFlow's model settings and needs no code here. This is not yet
confirmed on the owner's instance.

Two request rules come with reranking (source at v0.27.3): `page` must be 1, and the candidates
(`rerank_candidates_count`, default 64) must cover `page` times `page_size`. v0.2.1 forwards
`page` and allows `page_size` up to 100, so a reranked call can fail on either.

The owner's server is needed to confirm the cause and to capture what a reranked response looks
like. A read-only diagnosis script is prepared for that run:
`tools/rerank_diagnose.py` next to this spec. It reads the settings like the server, lists the
tenant's models with their stored base URL, tries each rerank model, and probes the request
rules. It was tested offline against `tools/fake_ragflow.py`, a fake that reproduces the error.
It prints no key, query or document text.

### 2.7 RAGFlow releases differ

| Releases | Layout | Retrieval endpoint |
|---|---|---|
| up to v0.25.x | Python, `api/apps/sdk/doc.py` | `retrieval_test` |
| v0.26, v0.27 | Python service with `api/apps/restful_apis/`, Go parts in the repository | `chunk_api.py`, routes `/retrieval` and `/datasets/search` |
| v1.0.0 (2026-11-06), v1.1.0 (2026-12-07) | Go service (`internal/`, no `api/apps`) | not read |

Consequences for the port: the documented shape of one version is not proof for another, and the
owner's version is unknown until the live run. The tests replay the captured responses of the
owner's instance next to the shapes documented for v1.x.

## 3 Rust ecosystem, checked 2026-12-07

| Crate | Version | Note |
|---|---|---|
| `rmcp` | 3.12.1 | official SDK (`modelcontextprotocol/rust-sdk`). README: implements the stable MCP 2026-07-28 specification and stays compatible with 2025-11-25 and earlier. `rust_version` 1.88. |
| `reqwest` | 0.13.5 | `rust_version` 1.85. Default TLS is rustls (`default-tls = ["rustls"]`). |
| `tokio` | 1.54.1 | `rust_version` 1.85 |
| `serde` / `serde_json` | 1.0.229 / 1.0.157 | `rust_version` 1.71 for `serde_json` |
| `thiserror` | 2.0.21 | |
| `tracing` / `tracing-subscriber` | 0.1.44 / 0.3.23 | |
| `schemars` | 1.2.3 | JSON Schema for tool parameters; re-exported by `rmcp` |
| `wiremock` | 0.6.5 | local HTTP mocking for tests |
| `cargo-llvm-cov` | 0.9.4 | coverage for CI |
| `cargo-audit` / `cargo-deny` | 0.23.0 / 0.22.3 | RustSec advisory checks |

- `rmcp` features used: `base64`, `macros`, `server`, `schemars`. Its defaults are
  `base64, chrono, macros, server`; `server` implies `schemars` and `transport-async-rw`. The crate
  has no `transport-io` feature (corrected 2026-12-14, task 1.1).
- RUSTSEC-2026-0543 (issued 2026-11-17): `chrono` is unmaintained and has no patched version. With
  `default-features = false` and the features above, `cargo tree -i chrono` on a scratch manifest
  reports no such package. `rmcp` itself depends on `jiff`.
- That scratch manifest resolved to 222 packages across all platforms. The rustls backend pulls
  `aws-lc-rs`, which compiles C code, so building from source needs a C toolchain.
- `reqwest` 0.13 renamed its TLS features: `rustls-tls` (0.12) is now `rustls`.
- CodeQL: Rust support was announced in public preview on 2025-06-30 (GitHub changelog). Its
  status and build mode need confirming when the workflow is changed.
- This machine: rustc and cargo 1.98.1, rustup 1.29.1. No Kiro CLI. Sibling repositories keep
  specs in `.kiro/specs/<name>/`, the layout used here.

Crates for the provider calls of query deepening, measured 2026-12-07. Each was added on a
scratch manifest that holds the planned dependencies: 224 packages, no `chrono`.

| Crate | Latest release | Added packages | `chrono` in the tree | Fit |
|---|---|---|---|---|
| none, `reqwest` directly | 0.13.5 | 0 | no | two chat calls with a JSON answer; about 40 lines of types |
| `async-openai` | 0.43.0 (2026-11-01) | 10 | no | typed chat completions, JSON-schema response format with `strict`, custom base URL and headers, takes the shared HTTP client |
| `genai` | 0.7.7 (2026-12-03) | 49 | yes | many providers in one client |
| `rig-core` | 0.47.2 (2026-12-02) | 49 | no | agent framework, far more than two calls |
| `dspy-rs` (DSRs) | 0.7.3 (2025-11-14) | 230 | yes | DSPy counterpart: signatures, predictors, optimizers. README names OpenAI and local models, not OpenRouter. 84 open issues. |
| `dsrust` | 0.1.0-alpha.3 (2026-09-03) | not measured | | DSPy port in alpha, about a hundred downloads |

v0.2.1 uses DSPy for two `ChainOfThought` signatures and nothing else: no optimizer, no compiled
program.

## 4 Design decisions

### Decision: SDK
- **Context**: the server speaks MCP over stdio with eight tools.
- **Alternatives**: hand-written JSON-RPC (no dependency churn, but framing, lifecycle and schema
  generation are rebuilt); a community crate.
- **Selected**: `rmcp` with its macro tool router, which derives `tools/list` from the handlers.
- **Trade-off**: releases are weekly, so the API moves. Pin the version in `Cargo.lock` and keep
  every use of the SDK inside one module, with handlers as plain functions over the project's own
  types so that they can be tested without the SDK.

### Decision: HTTP and JSON
- **Selected**: `reqwest` (async, shared client, default rustls) and `serde_json` with
  `preserve_order`, so that pass-through responses keep the field order RAGFlow sent, as Python's
  `json.dumps` did.

### Decision: query deepening without DSPy
- **Context**: DSPy is Python-only. In v0.2.1 the loop never runs (2.1). The owner prefers a
  targeted crate over a DSPy counterpart (2026-12-07).
- **Alternatives**: drop deepening; keep a Python side process; a DSPy counterpart (`dspy-rs`,
  `dsrust`); a provider client crate; `reqwest` directly.
- **Selected**: `async-openai` 0.43 with its `chat-completion` feature and the default `rustls`
  (the crate has that feature; the correction of 2026-12-14, task 1.1, that it has none, was
  itself wrong and is set right 2026-12-15, task 3.1), on the shared HTTP client,
  with a JSON-schema response format for the answer. Each pass makes two calls, analyze and
  refine, with the inputs built by the truncation rules in v0.2.1. The crate is used in
  `deepening/llm.rs` only, behind the `Provider` trait.
- **Rejected**: the counterparts. `dspy-rs` adds 230 packages and brings `chrono` back; `dsrust`
  is an alpha. Both offer optimizers this project does not use.
- **Zero-dependency fallback**: the same two calls over `reqwest`, if the owner wants no added
  crate. About 40 lines of types replace it.
- **Not ported**: DSPy's prompt wording and its reasoning field, and the merge call.
- **Trade-off**: rewritten queries differ from one run to the next, as they did with DSPy. Parity
  is at the level of steps, inputs, control flow and metadata. The loop needs a live check.
- **Follow-up**: confirm on the owner's providers that the model accepts a JSON schema in
  `response_format`. If it does not, retry once with JSON instructions in the prompt only.

### Decision: reranking fails loudly
- **Context**: the owner's first priority. RAGFlow's failure reaches the client as a result (2.6).
- **Alternatives**: leave it as in v0.2.1; retry without reranking and say so; report the failure.
- **Selected**: report it. A RAGFlow body with a `code` other than 0 becomes a failed call that
  carries RAGFlow's message and, for the known URL problem, a hint. Reranking follows RAGFlow's
  request rules. The server never drops reranking on its own.
- **Rationale**: a silent fallback is what hid the broken deepening.
- **Deferred**: a rerank provider called by the server itself, independent of RAGFlow's model
  settings. It becomes a follow-up spec if the live run shows that RAGFlow's reranking cannot be
  made to work.

### Decision: crate location during the move
- **Selected**: crate at the repository root (`Cargo.toml`, `src/`) beside `src/ragflow_claude_mcp`.
  The final layout is the standard one with no later move. Hatch builds from
  `src/ragflow_claude_mcp` only, and Rust ignores the subdirectory.
- **Alternative rejected**: a `rust/` directory moved to the root at cutover (one more large commit).

### Decision: parity first, changes by list only
- **Selected**: every intended difference from v0.2.1 is written down in Requirement 8 and signed
  off. A difference found during implementation is added there before it ships.

### Decision: evidence
- **Selected**: three layers. A fake RAGFlow on localhost proves the HTTP contract. An in-process
  MCP session proves the tool contract. Golden fixtures recorded from the v0.2.1 binary prove the
  tool list and the tool results.

### Decision: CI security and distribution
- **Selected**: `cargo audit` or `cargo deny` replaces Bandit. CodeQL runs in one configuration,
  chosen by the owner (the changelog warns against two). Release binaries come from the tag
  workflow, as in `backup_manager`. No crates.io publishing by this spec: the repository had no
  license at the time; since 2026-12-08 it is MIT (decision 8).

## 5 Test mapping

Target names are proposals; the scenario is what must be kept.

| # | v0.2.1 test | Scenario to keep | Rust module |
|---|---|---|---|
| 1 | `test_server_initialization` | client keeps URL, key and cache | client |
| 2 | `test_list_datasets_success` | one page without `total`; cache filled, case-insensitive | datasets |
| 3 | `test_list_datasets_pagination_bug_repro` | two pages of 30, `total` 60, gives 60 and at least two requests | datasets |
| 4 | `test_find_dataset_by_name_success` | exact name gives the ID | datasets |
| 5 | `test_find_dataset_by_name_not_found` | unknown name gives not-found | datasets |
| 6 | `test_retrieval_query_success` | chunks come back | retrieval |
| 7 | `test_retrieval_query_multiple_datasets` | body carries both dataset IDs | retrieval |
| 8 | `test_dataset_cache_bug_scenario` | cleared cache is refilled on lookup | datasets |
| 9 | `test_empty_cache_error_message` | error carries the name and an empty list of names | datasets |
| 10 | `test_cache_preservation_on_empty_response` | empty listing leaves the cache as it was | datasets |
| 11 | `test_dspy_available_flag` | availability flag is a boolean | none: replaced by the provider-configured tests under deepening |
| 12 | `test_retrieval_with_deepening_fallback` | a result comes back when deepening cannot run | deepening |
| 13 | `test_deepening_disabled_when_dspy_unavailable` | level 2 without a provider gives the standard result unchanged | deepening |
| 14 | `test_cf_headers_added` | both Cloudflare headers present | client |
| 15 | `test_cf_headers_not_added_without_credentials` | neither header without credentials | client |
| 16 | `test_cf_headers_included_in_api_calls` | first page asked with `page=1`, `page_size=100` | client, now asserted on the wire |
| 17 | `test_api_error_handling` | a transport failure propagates | client |
| 18 | `test_malformed_response_handling` | a response without `code` gives an empty normalized result and an untouched cache | datasets |
| 19 | `test_get_ragflow_client_with_env_vars` | environment wins over file | config |
| 20 | `test_get_ragflow_client_with_config_file` | file values used, custom reranking model kept | config |
| 21 | `test_get_ragflow_client_missing_config` | missing settings give the configuration message | config |
| 22 | `test_get_ragflow_client_singleton` | one client, file read once | server |
| 23 | `test_dspy_openrouter_configuration` | OpenRouter settings lead to deepening metadata | deepening |
| 24 | `test_openrouter_config_validation` | OpenRouter without a key falls back, no metadata | deepening |
| 25 | `test_dspy_openai_configuration` | OpenAI settings lead to deepening metadata | deepening |
| 26 | `test_load_config_file_not_found` | missing file is not an error | config |
| 27 | `test_load_config_json_decode_error` | invalid JSON gives `Invalid JSON in config.json` | config |
| 28 | `test_load_config_success` | file is parsed | config |

Tests 23 and 25 need a new meaning. In v0.2.1 they only prove that a mocked loop's output is
copied. In the port they run the real loop against a fake provider and the documented RAGFlow
response shape.

## 6 Risks

| Risk | Mitigation |
|---|---|
| `rmcp` API changes between releases | exact pin in `Cargo.lock`; SDK used in one module only |
| Deepening is switched on for the first time | owner sign-off (Requirement 8); live check at level 1 before release; README states cost and data flow |
| Rewritten queries differ from DSPy's | accepted; steps, inputs and metadata are specified instead |
| Windows differences (stdio, interrupt, paths with spaces) | CI matrix includes Windows; live check with Claude Desktop on the owner's machine |
| A C toolchain is needed to build from source | release binaries are the primary install path; README says so |
| An advisory appears in a dependency | weekly audit job; `chrono` already avoided |
| Two implementations on `main` during the move | CI runs both suites; Python stays the released one until the Rust tag |
| Rollback needed after cutover | revert the cutover commit; `v0.2.1` stays installable |
| `top_k` is deprecated upstream | outside this port; owner confirms behavior on the RAGFlow version in use |
| The rerank cause is not the one suspected | the diagnosis script reads the stored model configuration and the real message; the fix follows what it shows |
| RAGFlow responses differ by release | fixtures captured from the owner's instance; the documented v1.x shapes replayed next to them |
| RAGFlow's reranking cannot be made to work | the server reports the cause; a provider called directly comes through an addendum to this spec (decision 13) (decision "reranking fails loudly") |

## 7 Open questions for the owner

Decided on 2026-12-08; the outcomes are in `design.md`, section Decisions.

| # | Question | Default in this spec |
|---|---|---|
| 1 | Port deepening and make it work, or drop it? | Port and fix; it starts making provider calls |
| 2 | Version of the first Rust release | `0.3.0` |
| 3 | Keep the two inert session tools? | Keep; the README lists them |
| 4 | Mark failed tool calls with the MCP error flag? | No; keep the text form of v0.2.1 |
| 5 | Shell scripts: leave, delete, or port to a subcommand later | Leave untouched |
| 6 | Which CodeQL configuration scans Rust | Owner picks one; default setup is the one active today |
| 7 | Return the merge result in metadata instead of dropping the call | Drop the call |
| 8 | Add a license and publish to crates.io | No (superseded 2026-12-08: MIT license, still no crates.io; decision 8) |
| 9 | Keep publishing releases to Gitea | Yes (superseded 2026-12-08 by decision 17: nothing on Gitea from cutover on) |
| 10 | Reranking fails on the RAGFlow side: report the failure, or retry without reranking | Report it (criterion 6.14) |
| 11 | Crate for the provider calls: `async-openai`, or `reqwest` with no added crate | `async-openai`, default features only |
| 12 | Who corrects the rerank model's base URL in RAGFlow, if the live run confirms it | The owner, in RAGFlow's model settings |
| 13 | Call a rerank provider directly from the server if RAGFlow's reranking stays broken | No; a separate spec (superseded 2026-12-08: yes, if needed, as an addendum to this spec; decision 13) |

## References

- v0.2.1 source and tests in this repository; `CHANGELOG.md`, `README.md`, `AGENTS.md`.
- RAGFlow API reference: `https://github.com/infiniflow/ragflow/blob/main/docs/references/http_api_reference.md`
- Rust SDK: `https://github.com/modelcontextprotocol/rust-sdk`, crate `rmcp` 3.12.1 on crates.io and docs.rs.
- Advisory: `https://rustsec.org/advisories/RUSTSEC-2026-0543.html`
- CodeQL Rust preview: `https://github.blog/changelog/2025-06-30-codeql-support-for-rust-now-in-public-preview`
## 8 Corrections and additions, 2026-12-08

- Corrected in 2.2: the provider settings are read once per process, and again only after a
  configuration that failed.
- Corrected in 2.2: the match sort raises when two matches of equal score hold `update_time` values
  that Python cannot order together, and the status becomes `error`.
- Added: a listing that fails during the second step of a name lookup is logged and swallowed;
  `PROVIDER` is compared in lower case; the two OpenRouter headers are sent together and only when
  `OPENROUTER_SITE_URL` is set; the two session tools need a configuration like every other tool.
- CI: every job runs on `ubuntu-latest`, on GitHub and on the Gitea instance; the Gitea runners are
  Linux. GitHub's runner images retired the standard Intel macOS image (`macos-13`) at the end of
  2025. Corrected 2026-12-14, from the runner-images list of that day: hosted Intel macOS runners
  exist again as larger runners, `macos-26-intel` (also `macos-26-large`) and `macos-15-intel`
  (also `macos-15-large`), which the repository owner enables in the repository settings;
  `ubuntu-22.04` is still offered.
- Measured on the owner's machine, v0.2.1: about 2.0 seconds from start to the `initialize` answer,
  nearly all of it importing `mcp`, `dspy` and `litellm`; 1 to 8 milliseconds per tool call besides
  the network; the server's own code is about 0.4 percent of a run of 780 tool calls under
  cProfile. A documents response without `total` makes a document listing cost 1,001 requests, 1.6
  seconds against a local stand-in.
- rust-anything 5.2.0 (installed with `cargo install`; its npm package lacks the Windows binary):
  its profile finds no hot function under a mixed workload and picks `validate_dataset_ids` when
  searches cover 200 datasets. `rust/validate-dataset-ids-rs` holds that port, a Python extension
  module that is not switched on; 234 recorded cases match. The owner keeps it out of the
  repository (decision of 2026-12-08).
- The decisions of section 7 were taken on 2026-12-08; the outcomes are in `design.md`, Decisions.
- Measured on 2026-12-15 with v0.2.1, whose analysis call
  `dspy.ChainOfThought(AnalyzeSearchResults)` ran against a local server that answers one
  failure (`uv run --locked`; litellm 1.96.2, dspy 3.3.0): DSPy hands LiteLLM
  `num_retries=3`. A call that answers 429 or 5xx, or whose connection closes, goes out seven
  times, 6 to 9 seconds, when `DSPY_MODEL` does not start with `openrouter/`, and every
  failure, 401 and 400 included, goes out four times, about 3 seconds, when it does. LiteLLM
  alone repeats twice for its OpenAI handler and not at all for its OpenRouter handler; the
  note of task 3.3 took that for the whole (design decision 31).