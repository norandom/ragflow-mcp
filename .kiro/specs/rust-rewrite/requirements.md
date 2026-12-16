# Requirements Document

## Introduction

This spec ports `ragflow-claude-mcp` from Python to Rust. The result is one native binary,
`ragflow-claude-mcp`, that an MCP client starts over stdio in place of
`uv run … ragflow-claude-mcp`. Clients, their configurations, `config.json` and the tool surface
stay as they are, apart from the changes in Requirement 8.

Reranking was the owner's first priority for this port. On 2026-12-15 the owner took it out of
this release: the rerank model configuration that reranking needs in RAGFlow does not work on the
owner's instance (criterion 8.24; design decision 26). The server sends no `rerank_id`. Reranking
is taken up again when that configuration works.

Terms used below:

- **the server**: the Rust binary produced by this spec.
- **v0.2.1**: the Python implementation at tag `v0.2.1`, the reference for parity.
- **parity**: a client cannot tell the server from v0.2.1, except by the changes in Requirement 8.

## Boundary Context

- **In scope**: the MCP server, the RAGFlow client, name resolution and caching, query deepening
  in three levels, configuration, tests, CI with native builds on Linux, Windows and macOS, the
  release workflow, the MIT license file, install documentation, and removal of the Python
  implementation.
- **Out of scope**: new tools or options; document upload (a stub in v0.2.1); an HTTP or SSE
  transport; changes to RAGFlow; publishing to crates.io, which the MIT license allows; the
  shell scripts at the repository root and under `scripts/legacy/`; Rust jobs on Gitea.
- **Adjacent expectations**: the client configuration format of Claude Desktop, Codex and
  Antigravity CLI; the main-only workflow in `AGENTS.md`; GitHub and Gitea Actions running side
  by side for the Python implementation until cutover, and GitHub alone for Rust; the Dependabot
  policy of no routine version pull requests.

## Requirements

### Requirement 1: MCP tool surface parity

**Objective:** As an MCP client or an agent using it, I want the server to offer the same tools,
results and errors as v0.2.1, so that existing client configurations and prompts work unchanged.

#### Acceptance Criteria

1. The server shall expose exactly eight tools and no others: `ragflow_list_datasets`,
   `ragflow_list_documents`, `ragflow_get_chunks`, `ragflow_list_sessions`,
   `ragflow_reset_session`, `ragflow_retrieval`, `ragflow_retrieval_by_name` and
   `ragflow_list_documents_by_name`.
2. When a client calls `tools/list`, the server shall return for each tool the same name,
   description, property names, property types, property descriptions, required properties and
   numeric bounds as v0.2.1 (`server.py:104-282`), with one difference: the description of
   `deepening_level` is the text of criterion 7.19 (approved change 8.9).
3. When a client calls `initialize`, the server shall report the server name `ragflow-mcp`, the
   crate version as the server version, the tools capability with change notifications enabled,
   and the logging capability.
4. The server shall communicate over stdio and shall write nothing to stdout except MCP protocol
   messages.
5. When a tool call succeeds, the server shall return exactly one text item holding the result as
   JSON indented by two spaces.
6. The server shall return the top-level result shapes in Table 1.

   **Table 1: result shape per tool**

   | Tool | Result |
   |---|---|
   | `ragflow_list_datasets` | `{"code": 0, "data": [dataset, …], "total": <number of items in data>}` |
   | `ragflow_list_documents` | `{"code": 0, "data": {"docs": [document, …], "total": <number of items in docs>}}` |
   | `ragflow_list_documents_by_name` | `{"dataset_found": {"name", "id"}, "documents": <result of ragflow_list_documents>}` |
   | `ragflow_get_chunks` | the RAGFlow response as received |
   | `ragflow_retrieval` | the RAGFlow response as received, plus `metadata` when criterion 6.5 or 7.11 applies |
   | `ragflow_retrieval_by_name` | `{"datasets_found": [{"name", "id"}, …], "retrieval_result": <result of ragflow_retrieval>}` |
   | `ragflow_list_sessions` | `{}` |
   | `ragflow_reset_session` | the plain text `No active session found for dataset {first 10 characters of dataset_id}...` |

7. When a tool returns a RAGFlow response, the server shall keep every field and the field order
   of that response and shall add nothing except the `metadata` object required by criterion 6.5
   or 7.11.
8. When a tool call fails, the server shall return exactly one text item with the text given in
   Table 2, and shall not answer with a protocol error.

   **Table 2: text of a failed tool call**

   | Failure | Text |
   |---|---|
   | Invalid argument | `Validation Error: {message}` |
   | Dataset not found | `{message}` |
   | RAGFlow API error or connection error | `API Error: {message}` |
   | Configuration error | `Configuration Error: {message}` |
   | Any other failure | `Error: {message}` |

9. The server shall apply the defaults in Table 3 to both retrieval tools.

   **Table 3: argument defaults**

   | Argument | Default |
   |---|---|
   | `top_k` | 1024 |
   | `similarity_threshold` | 0.2 |
   | `page` | 1 |
   | `page_size` | 10 |
   | `deepening_level` | 0 |
   | `document_name` | absent, which means no filter |

### Requirement 2: Configuration

**Objective:** As a user, I want to keep my `config.json` and environment variables, so that
moving to the server means changing one command in my client.

#### Acceptance Criteria

1. The server shall read settings from the file named by `RAGFLOW_CONFIG_PATH`, or from
   `config.json` in the working directory when that variable is unset.
2. If the settings file does not exist, the server shall log a warning and use environment
   variables only.
3. If the settings file is not valid JSON, the server shall fail configuration with
   `Invalid JSON in {path}: {detail}`.
4. If the settings file is valid JSON but not an object, the server shall fail configuration with
   `config.json must contain a JSON object`.
5. If the settings file cannot be read for any other reason, the server shall fail configuration
   with `Failed to load configuration: {detail}`.
6. The server shall accept the settings in Table 4. An environment variable that is set shall
   override the same-named file value, even when the variable is empty.

   **Table 4: settings**

   | Setting | Purpose | Needed |
   |---|---|---|
   | `RAGFLOW_CONFIG_PATH` | path of the settings file (environment only) | no |
   | `RAGFLOW_BASE_URL` | base URL of the RAGFlow instance, without `/api/v1` | yes |
   | `RAGFLOW_API_KEY` | bearer token for RAGFlow | yes |
   | `CF_ACCESS_CLIENT_ID`, `CF_ACCESS_CLIENT_SECRET` | Cloudflare Access service token | no, both or neither |
   | `PROVIDER` | deepening provider, `openai` (default) or `openrouter` | for deepening |
   | `DSPY_MODEL` | deepening model; default `openai/gpt-4o-mini` | no |
   | `OPENAI_API_KEY` | key for provider `openai` | for deepening with OpenAI |
   | `OPENROUTER_API_KEY` | key for provider `openrouter` | for deepening with OpenRouter |
   | `OPENROUTER_SITE_URL`, `OPENROUTER_SITE_NAME` | attribution headers for OpenRouter | no |

   `RAGFLOW_DEFAULT_RERANK`, which v0.2.1 reads, is not a setting of the server (criterion 8.24):
   a value in the file or in the environment changes nothing.

7. If `RAGFLOW_BASE_URL` or `RAGFLOW_API_KEY` is unset or empty, the server shall fail
   configuration with `RAGFLOW_BASE_URL and RAGFLOW_API_KEY must be set in config.json or
   environment variables`.
8. If the base URL does not start with `http://` or `https://`, the server shall fail
   configuration with `RAGFLOW_BASE_URL must start with http:// or https://`.
9. If the trimmed API key is shorter than 10 characters, the server shall fail configuration with
   `RAGFLOW_API_KEY appears to be invalid (too short)`.
10. The server shall run the checks of criteria 2.7, 2.8 and 2.9 in that order.
11. The server shall create the RAGFlow client on the first tool call and reuse it. It shall do
    so for every tool, including `ragflow_list_sessions` and `ragflow_reset_session`, so that
    without a configuration even those two answer with the configuration error. If creation
    fails, the server shall report the failure for that call and attempt creation again on the
    next call.
12. While both `CF_ACCESS_CLIENT_ID` and `CF_ACCESS_CLIENT_SECRET` are non-empty, the server shall
    send the headers `CF-Access-Client-Id` and `CF-Access-Client-Secret` with every request to
    RAGFlow. If either is empty, the server shall send neither.
13. The server shall not contact RAGFlow or a deepening provider before the first tool call.
14. A `config.json` written for v0.2.1 shall be accepted unchanged, including one that holds only
    the two RAGFlow entries.

### Requirement 3: RAGFlow HTTP client

**Objective:** As an MCP client, I want the server to call the same RAGFlow endpoints with the
same requests as v0.2.1, so that it works with every RAGFlow instance that works today.

#### Acceptance Criteria

1. The server shall remove trailing slashes from the base URL and build each request URL as
   `{base_url}/api/v1/...`.
2. The server shall send `Authorization: Bearer {RAGFLOW_API_KEY}`, `Content-Type: application/json`
   and the user agent `RAGFlow-MCP-Server/1.0.0` with every request to RAGFlow.
3. The server shall give each request a 10-second connect timeout and a 30-second total timeout.
4. If RAGFlow answers with a status other than 200, the client shall fail with the API error
   `RAGFlow API error: {reason}`, where `{reason}` is the standard reason phrase of the status.
5. If RAGFlow answers 200 with a body that is not valid JSON, the client shall fail with the API
   error `Invalid JSON response from RAGFlow API`.
6. If a connection to RAGFlow cannot be established, breaks or times out, the client shall fail
   with the connection error `Failed to connect to RAGFlow API: {detail}`.
7. When listing datasets, the server shall request `GET /api/v1/datasets` with `page` starting at
   1 and `page_size=100`, and shall stop at the first of these: a page whose `code` is not 0; a
   page whose `data` is not an array; an empty page; a collected count that reaches the `total`
   of the first page; the 201st page.
8. The server shall treat a missing `total` on the first dataset page as 0, which stops the
   listing after that page.
9. When listing documents, the server shall request `GET /api/v1/datasets/{dataset_id}/documents`
   with `page` starting at 1 and `page_size=100`, and shall stop at the first of these: a page
   whose `code` is not 0; a page whose `data` is not an object or whose `data.docs` is not an
   array; an empty page; a collected count that reaches the `total` of the first page, read from
   `data.total` and else from the top level; the 1001st page.
10. The server shall treat a missing `total` on the first document page as unknown, so that the
    listing continues to an empty page.
11. When a listing page ends the listing through its `code`, `data` or `docs`, the server shall
    log an error and return the items collected so far under `code` 0 instead of failing the call.
12. If a listing response is JSON but not an object, the client shall fail with the API error
    `Invalid response format from datasets API` or `Invalid response format from documents API`.
13. When chunks are requested, the server shall request
    `GET /api/v1/datasets/{dataset_id}/documents/{document_id}/chunks` and return the response as
    received.
14. The server shall ignore proxy settings and shall trust the certificate authorities of the
    operating system's store, as v0.2.1 does, so that an instance behind a proxy setting or a
    private authority keeps working.

### Requirement 4: Input validation

**Objective:** As the server, I need to reject malformed arguments before they reach RAGFlow, so
that bad input fails with a clear message.

#### Acceptance Criteria

1. The server shall validate arguments with the rules and messages in Table 5.

   **Table 5: validation rules**

   | Argument | Rule | Messages |
   |---|---|---|
   | `dataset_id`, `document_id` | non-empty; at most 100 characters; ASCII letters, digits, `_` and `-` only | `… ID must be a non-empty string`, `… ID contains invalid characters`, `… ID too long (max 100 characters)`, with `Dataset` or `Document` |
   | `dataset_ids`, `dataset_names` | a non-empty array; each item by its own rule | `Dataset IDs must be a list`, `Dataset IDs list cannot be empty`; the same with `Dataset names` |
   | `query` | non-empty; 2 to 1000 characters after trimming; the characters `< > & " '` and backtick are removed | `Query must be a non-empty string`, `Query must be at least 2 characters long`, `Query too long (max 1000 characters)` |
   | `dataset_name`, `document_name` | non-empty; at most 200 characters after trimming | `… name must be a non-empty string`, `… name too long (max 200 characters)`, with `Dataset` or `Document` |
   | `page` | integer from 1 to 1000 | `Page must be a positive integer starting from 1`, `Page number too high (max 1000)` |
   | `page_size` | integer from 1 to 100 | `Page size must be a positive integer`, `Page size too large (max 100)` |
   | `similarity_threshold` | number from 0.0 to 1.0; an integer counts as a number | `Similarity threshold must be a number`, `Similarity threshold must be between 0.0 and 1.0` |
   | `top_k` | integer from 1 to 10000 | `top_k must be a positive integer`, `top_k too large (max 10000)` |
   | `deepening_level` | integer from 0 to 3 | `Deepening level must be an integer`, `Deepening level must be between 0 and 3` |

2. The server shall check the length of a query after trimming and before it removes the
   characters of Table 5.
3. The server shall validate the arguments of a retrieval in this order: dataset IDs, query,
   document name, page, page size, similarity threshold, `top_k`. When deepening is requested, it
   shall check `deepening_level` after the query and before the document name. When several
   arguments are invalid, the first message shall match v0.2.1.
4. The server shall apply the default of Table 3 to an absent argument and shall not validate it.
5. The server shall validate the dataset ID before a session reset.
6. When `deepening_level` is above 3, the server shall fail with
   `Validation Error: Deepening level must be between 0 and 3`. When it is 0 or below, the server
   shall run a standard retrieval.
7. If an argument has the wrong JSON type, the server shall reject the call before the tool runs,
   and shall answer it as a failed call of Table 2 with the text `Validation Error: {message}`,
   not with a protocol error.
8. When a required argument is missing, the server shall validate it as if the call gave JSON
   `null` and shall answer it as a failed call of Table 2 with the message of Table 5, for example
   `Validation Error: Dataset ID must be a non-empty string` for a missing `dataset_id`.

### Requirement 5: Name resolution and cache

**Objective:** As an agent, I want to name datasets and documents instead of quoting IDs, so that
I can search without listing IDs first.

#### Acceptance Criteria

1. When resolving a dataset name, the server shall try in this order: a case-insensitive exact
   match in the cache; one full dataset listing followed by the same lookup; a fuzzy match. If
   that listing fails, the server shall log the error and go on to the fuzzy match, as v0.2.1
   does; the call fails only when no step matches.
2. The fuzzy rule shall return the first cached name, in the order the names were cached, that
   contains the requested name or is contained by it, ignoring case.
3. If none of the three steps matches, the server shall fail with
   `Dataset '{name}' not found. Available datasets: [{names}]`. `{names}` lists the cached dataset
   names in Python list style, for example `['Finance', 'Legal']`.
4. When resolving several names, the server shall validate the whole list first and then resolve
   the names in order. If one name fails, the call fails.
5. When a by-name tool does not find a name on the first attempt, the server shall refresh the
   dataset cache once and retry the lookup before failing. If that refresh fails, the call shall
   fail with the error of the refresh.
6. The server shall keep at most 500 entries in the dataset cache, expire an entry 30 minutes
   after it was written, evict the least recently used entry when the cache is full, and remove
   expired entries at most once every 5 minutes.
7. When a dataset listing yields at least one valid name and ID, the server shall add or overwrite
   those entries and keep every other entry. When it yields none, the server shall leave the cache
   unchanged.
8. When a document name is given, the server shall list the documents of the dataset. A document
   matches when its lower-cased name contains the lower-cased requested name, or the reverse.
9. The server shall score each match by Table 6 and sort by score, then by `update_time`, highest
   first. It shall report `single_match` for one match, `multiple_matches` for several,
   `not_found` for none, and `error` when the documents could not be listed or the comparison of
   criterion 5.10 fails.

   **Table 6: document match score**

   | Condition | Points |
   |---|---|
   | lower-cased names are equal | 100 |
   | document name starts with the requested name | 50 |
   | document name contains the requested name | 30 |
   | requested name contains the document name | 20 |
   | `update_time` is present and not empty | 0.1 |
   | document name contains `2024`, `2023`, `latest`, `current` or `new` | 5 |

10. The server shall compare `update_time` only between matches of equal score, as v0.2.1 does:
    two numbers numerically (a boolean counts as a number), two texts by character order, two
    missing values as equal. Any other pairing of two compared values makes the comparison fail,
    and the server shall then report the status `error` with no matches.
11. Each match shall carry `id`, `name`, `score`, `size` (0 when absent), `create_time` and
    `update_time` (empty text when absent). The match result shall carry `status`, `matches`, and
    `document_id` and `document_name` of the best match when there is one.

### Requirement 6: Retrieval

**Objective:** As an agent, I want to retrieve chunks with the same options as today, so that my
existing calls return the same results.

#### Acceptance Criteria

1. The server shall send a retrieval as `POST /api/v1/retrieval` with a JSON object whose keys, in
   this order, are `question`, `dataset_ids`, `top_k`, `similarity_threshold`, `page` and
   `page_size`.
2. The server shall add `document_ids` as a one-element array only when a document filter found a
   match.
3. The server shall send neither `rerank_id` nor `rerank_candidates_count`, whatever a call asks
   for: reranking is left out of this release (criterion 8.24).
4. If `document_name` is empty, the server shall send no `document_ids` and shall add no
   `metadata`.
5. When `document_name` is not empty, the server shall resolve it in the first dataset only. It
   shall send `document_ids` with the best match when the status is `single_match` or
   `multiple_matches`, and none when the status is `not_found` or `error`. In every case it shall
   add `metadata.document_filtering` with the full match result.
6. If a retrieval response is JSON but not an object, the client shall fail with the API error
   `Invalid response format from RAGFlow API`.
7. If listing the documents for a filter fails with an API, connection or validation error, the
   server shall fail the retrieval with that error. If the listing reports a `code` other than 0,
   the server shall continue without a filter.
8. When `ragflow_retrieval_by_name` runs, the server shall pair each requested name with its
   resolved ID in request order under `datasets_found`.
9. If a retrieval response or a chunk response carries a `code` other than 0, the server shall
   fail the call with `API Error: RAGFlow returned code {code}: {message}` and shall not return
   the body as a result.
10. Withdrawn with reranking (criterion 8.24); the texts of criteria 10 to 14 stay for the day
    reranking is taken up again. When `use_rerank` is `true` and no default reranking model is
    configured, the server shall fail the call with `Configuration Error:
    RAGFLOW_DEFAULT_RERANK is not set; set it to a rerank model configured in RAGFlow` and shall
    send no request.
11. Withdrawn with reranking (criterion 8.24). When reranking is requested and `page` is not 1,
    the server shall fail the call with `Validation Error: Reranking supports page 1 only` and
    shall send no request.
12. Withdrawn with reranking (criterion 8.24). When reranking is requested with a `page_size`
    above 64, the server shall send `rerank_candidates_count` with that `page_size`, so that
    RAGFlow has enough candidates.
13. Withdrawn with reranking (criterion 8.24). When the message of a failed reranked call reports
    a URL without protocol, the server shall end the error text with `Check the base URL of
    rerank model '{rerank model}' in RAGFlow: it must start with http:// or https://.`
14. Withdrawn with reranking (criterion 8.24). The server shall not retry a failed reranked call
    without reranking. A failed rerank is a failed call.

### Requirement 7: Query deepening

**Objective:** As a researcher, I want the optional query refinement to work, so that I can trade
provider usage for better coverage.

#### Acceptance Criteria

1. When `deepening_level` is 0, the server shall run a standard retrieval and shall make no call
   to a provider.
2. When `deepening_level` is 1 to 3 and no provider is configured, the server shall run a standard
   retrieval, log the reason, and return the standard result without `metadata.deepening`.
3. When deepening runs, the server shall first retrieve with the original query and shall then
   run the steps of the requested level in Table 8. It shall stop before a pass when the analysis
   of the current results says that no refinement is needed.

   **Table 8: deepening levels**

   | Level | Name | Steps | Result |
   |---|---|---|---|
   | 1 | basic refinement | one pass | the re-search of the pass |
   | 2 | gap analysis | up to two passes; the analysis of the second pass examines the results of the first re-search for what is still missing, and the refinement of that pass targets it | the last re-search |
   | 3 | full optimization | up to three passes as level 2, then one combined result built from every search of the call (criterion 7.17) | the combined result |

   A pass is one analysis of the current results followed, when refinement is needed, by one
   refinement and one re-search with the refined query. The three levels are new behavior:
   v0.2.1 repeats the same pass up to `deepening_level` times and never runs (criterion 8.1).
4. The server shall take the chunks of a retrieval from `data.chunks` when `data` is an object,
   and from `data` when `data` is an array.
5. The server shall give the analysis the original query, the number of chunks, and a summary of
   the first five chunks: `content_with_weight`, else `content`, cut to 300 characters and followed
   by `...` when longer, each on the form `Result {n}: {text}`, joined by a line holding `---`.
6. The server shall use the text `No results found` when there are no chunks and
   `No content found in results` when no chunk has content.
7. The server shall give the refinement the original query, the missing aspects from the analysis,
   the number of the pass, and a context: the first 500 characters of `content_with_weight`, else
   `content`, of the first three chunks joined by one space, or `No context available`.
8. The server shall require each answer of a provider to be a JSON object and shall treat an answer
   that cannot be parsed as a failed pass.
9. If a provider call fails, times out or gives an answer that cannot be parsed, if a refined
   query fails the validation of a query, or if a re-search fails, the server shall end the loop
   and return the result of the last retrieval that succeeded, with the log entries written so
   far. Only a failure of the first retrieval, the one with the original query, fails the call.
10. The server shall run every retrieval of a deepening with the same dataset IDs and the same
    options, including the document filter and the page.
11. When deepening ran, the server shall add `metadata.deepening` with `original_query`,
    `final_query`, `queries_used`, `deepening_level`, `refinement_log`, `merged` (true when the
    result combines several searches), `searches_run` and, when `merged` is true,
    `unique_chunks`.
12. Each completed analysis shall add to `refinement_log` an object with `iteration`,
    `stage: "analysis"`, `result_quality`, `missing_aspects` and `refinement_needed`. Each
    completed refinement shall add an object with `iteration`, `stage: "refinement"`,
    `refined_query`, `reasoning` and `expected_improvement`.
13. The server shall configure the provider from Table 7 and from `DSPY_MODEL` in the form
    `provider/model`: it shall compare `PROVIDER` with `openai` and `openrouter` ignoring case,
    and shall send the name to OpenRouter as written and to OpenAI without a leading `openai/`.

    **Table 7: deepening providers**

    | `PROVIDER` | Endpoint | Key | Extra headers | Message when the key is missing |
    |---|---|---|---|---|
    | `openai` (default) | `https://api.openai.com/v1/chat/completions` | `OPENAI_API_KEY` | none | `OPENAI_API_KEY must be set when PROVIDER is 'openai'` |
    | `openrouter` | `https://openrouter.ai/api/v1/chat/completions` | `OPENROUTER_API_KEY` | `HTTP-Referer` and `X-Title` (with `OPENROUTER_SITE_NAME`, default `RAGFlow MCP Server`) together, and only when `OPENROUTER_SITE_URL` is set; otherwise none | `OPENROUTER_API_KEY must be set when PROVIDER is 'openrouter'` |
    | any other value | none | none | none | `Unknown provider '{provider}'. Supported providers: 'openai', 'openrouter'` |

14. When the provider configuration is invalid, the server shall log the message of Table 7 and
    run a standard retrieval, as in criterion 7.2.
15. The server shall give deepening a time budget of 60 seconds for the whole tool call, counted
    from the start of the first retrieval. It shall not start a model call or a re-search once
    the budget has run out, and shall cancel the one running when it runs out. When the budget
    ends deepening, the server shall return what criterion 9 or 17 defines.
16. The server shall never send the RAGFlow API key to a provider and never send a provider key to
    RAGFlow.
17. At level 3, when more than one search ran, the server shall build the combined result from the
    chunks of every search that succeeded: a chunk that several searches found is kept once, in
    the copy with the highest `similarity`; the chunks are ordered by `similarity`, highest
    first, a chunk without a numeric `similarity` last, and chunks of equal `similarity` in the
    order of their discovery; the list is cut to the `page_size` of the call. The combined result
    is the response of the last search with its chunks, wherever criterion 7.4 found them,
    replaced by that list, and its `total`, when the response has one, set to the number of chunks
    before the cut; every other field stays as RAGFlow sent it. The combined result is built
    without a provider call, also when the budget ended deepening early. When only one search
    ran, the server shall return that result unchanged and `merged` shall be false.
18. The server shall read the provider settings when a deepening first needs them. After a valid
    configuration it shall keep that configuration for the rest of the process; after an invalid
    one it shall read the settings again on the next deepening call, as v0.2.1 does.
19. The server shall describe `deepening_level` in `tools/list` as: `Level of query refinement
    (0-3). 0=none, 1=basic refinement: one refined search. 2=gap analysis: refined searches until
    the analysis finds nothing missing. 3=full optimization: gap analysis plus one result
    combined from every search. Default: 0`.

### Requirement 8: Approved behavior changes

**Objective:** As the owner, I want every intended difference from v0.2.1 listed and signed off,
so that the port does not change behavior by accident.

#### Acceptance Criteria

1. The server shall make query deepening work, with the three distinct levels of Table 8
   (criteria 7.3 and 7.17). In v0.2.1, deepening fails before its first provider call on the
   response RAGFlow documents, and its levels differ only in the number of passes. From this
   release on, `deepening_level` of 1 to 3 sends the query and result excerpts to the configured
   provider and adds provider cost and latency: at most two provider calls and two searches at
   level 1, four and three at level 2, six and four at level 3, within 60 seconds. A provider
   call that the library repeats because it failed counts as one call (criterion 8.29).
2. The server shall send a `similarity_threshold` of 0 as 0. v0.2.1 sends 0.2.
3. The server shall not make the third provider call of a deepening ("merge"). v0.2.1 runs it and
   discards its answer. The combined result of level 3 needs no provider call.
4. The server shall reject a query that is empty after the characters of Table 5 are removed, with
   `Validation Error: Query contains no searchable characters`.
5. The server shall write non-ASCII text in tool results as UTF-8. v0.2.1 writes it as `\uXXXX`
   escapes.
6. The server shall reject a dataset ID or document ID with leading or trailing whitespace.
   v0.2.1 accepts one trailing newline.
7. The server shall reject an argument of the wrong JSON type before the tool runs (criterion 4.7).
   v0.2.1 answers `Error: {Python type error}`.
8. The server shall let the SDK answer a call to a tool name it does not expose. v0.2.1 answers
   `Validation Error: Unknown tool: {name}`.
9. The server shall describe `deepening_level` as in criterion 7.19. v0.2.1's text names DSPy
   and promises three behaviors ("basic refinement", "gap analysis", "full optimization") that
   v0.2.1 does not implement.
10. The server shall report a RAGFlow body with a `code` other than 0 as a failed call
    (criterion 6.9). v0.2.1 returns it as a result, which is how a broken rerank model went
    unnoticed.
11. Withdrawn with reranking (criterion 8.24). The server shall refuse reranking without a
    configured model (criterion 6.10) and reranking with a `page` other than 1 (criterion 6.11).
    v0.2.1 sends both requests.
12. Withdrawn with reranking (criterion 8.24). When reranking is requested with a `page_size`
    above 64, the server shall send `rerank_candidates_count` (criterion 6.12). v0.2.1 sends
    nothing, and RAGFlow rejects the call with its default of 64 candidates.
13. If implementation reveals any other difference that a client can observe, the implementer
    shall add it to this list and obtain the owner's sign-off before the release.
14. The server shall log a listing page that ends the listing through its shape at ERROR
    (criterion 3.11): `data` that is not an array for datasets; `data` that is not an object or
    `docs` that is not an array for documents. The items collected so far come back under `code` 0.
    v0.2.1 logs these two cases at WARNING.
15. When the `total` of a listing is not a number, the server shall fail the call with
    `API Error: Failed to list datasets: total is not a number` or
    `API Error: Failed to list documents: total is not a number`. v0.2.1 fails with the text of a
    Python type error.
16. When a dataset of a listing has a `name` or an `id` that is not text, the server shall leave
    that dataset out of the cache and shall let the listing succeed. v0.2.1 fails the whole
    listing when a name is not text, and caches an ID that is not text as it is.
17. Three edge cases of the HTTP transport shall differ from v0.2.1. A response whose status has
    no standard reason phrase, the 520 to 524 of Cloudflare for example, shall fail with
    `API Error: RAGFlow API error: {number}`; v0.2.1 repeats the phrase the server sent. An API
    key that cannot be a header value, one with a control character for example, shall fail when
    the client is created; v0.2.1 creates the client and fails every request. The detail of a
    connection error shall be the text of the error of the HTTP library and of each error behind
    it, without the URL; v0.2.1 names the host.
18. Three configuration errors shall differ from v0.2.1. A setting whose file value is not text
    shall fail with `Configuration Error: {name} in {path} must be a string`; v0.2.1 fails later
    with `Error: {Python type error}`. For a file that is not JSON, the text after
    `Invalid JSON in {path}:` shall be the message of the JSON parser of the port. A file that is
    JSON but not an object shall fail with `Configuration Error: config.json must contain a JSON
    object`; v0.2.1 wraps the message in `Failed to load configuration: `.
19. When a required argument is missing, the server shall answer as a failed call of Table 2 with
    the message of Table 5 (criterion 4.8). v0.2.1's SDK answers
    `Input validation error: '{argument}' is a required property`.
20. For `deepening_level` outside 0 to 3, the server shall follow criterion 4.6 as a client sees
    it: the input schema of `ragflow_retrieval` leaves the range of `deepening_level` open, a
    value above 3 fails with `Validation Error: Deepening level must be between 0 and 3`, and a
    value of 0 or below runs a standard retrieval. v0.2.1's SDK rejects both before the tool runs
    with `Input validation error: ...`.
21. When two matches of a document name have the same score and both hold an array as
    `update_time`, the server shall answer with the status `error` and no match, as criterion
    5.10 says. v0.2.1 orders two arrays as Python orders lists.
22. When a document name is resolved and the best match has no `id` or an `id` that is not
    text, the server shall fail the call with `Error: Document '{document name}' in dataset
    {dataset ID} has no text ID to filter on`, with the name of the best match, and shall
    send no retrieval. v0.2.1 fails with the text of a Python type error.
23. When a document name was resolved and the answer of RAGFlow holds a `metadata` that is
    not an object, the server shall fail the call with `API Error: Retrieval query failed:
    metadata of the answer is not an object`. v0.2.1 fails with `API Error: Retrieval query
    failed: {Python type error}`.
24. The server shall leave reranking out of this release: neither retrieval tool shall have a
    `use_rerank` argument, a call that still sends `use_rerank` shall run a retrieval without
    reranking, the server shall read no `RAGFLOW_DEFAULT_RERANK`, and it shall send no `rerank_id`
    and no `rerank_candidates_count`. v0.2.1 offers reranking in both retrieval tools. The owner
    took the decision on 2026-12-15 (design decision 26) because the rerank model configuration
    that reranking needs in RAGFlow does not work on the owner's instance; the note of task 1.6
    holds the cause. Reranking is taken up again when that configuration works. Until then,
    criteria 6.10 to 6.14, 8.11 and 8.12 are withdrawn, and criterion 10.10 is changed with them.
25. A provider key, `OPENROUTER_SITE_URL` or `OPENROUTER_SITE_NAME` with a character that
    cannot go into a request header, a line break for example, shall make the provider
    configuration invalid: the server shall log
    `{setting} has a character that cannot be sent in a request header` at ERROR, with the
    line that says the call falls back, and shall answer with a standard retrieval, as
    criterion 7.14 says. v0.2.1 has no such check: it puts the key into the environment and
    lets the library of the provider fail each request with its own error.
26. The provider client shall ignore the proxy settings of the process, as the client of
    RAGFlow does (criterion 3.14). The OpenAI client of v0.2.1 follows them, so a user who
    reaches a provider only through a proxy reaches it in v0.2.1 and not in this release.
27. The server shall log the failure of a provider call with the text of the error of
    `async-openai`: for an error status, its status, its type and its message. v0.2.1 logs
    the text of the exception that its library raises.
28. A chunk of a retrieval that is not an object, or whose content is not text, shall count
    as a chunk without content: the pass goes on with the other chunks. v0.2.1 raises on it
    before the provider is called, which ends the deepening, and answers a standard
    retrieval, a second call to RAGFlow, without deepening metadata.
29. The server shall let `async-openai` repeat a provider call that answers 429 or 5xx, or
    whose connection cannot be made, up to three times, with a wait before each repeat that
    grows from 100 milliseconds or that the `Retry-After` header of the answer names. A 429
    whose error object has the type `insufficient_quota`, a 429 whose body is not an error
    object, a connection that closes before the answer, and every other answer shall go out
    once. The deadline of the call covers the repeats, and a repeated call counts as one
    provider call (criterion 8.1). v0.2.1 repeats more: a call that answers 429 or 5xx, or
    whose connection closes, goes out seven times (6 to 9 seconds) when `DSPY_MODEL` does not
    start with `openrouter/`, and every failure, a wrong key and a bad request included, goes
    out four times (about 3 seconds) when it does. The owner took the decision on 2026-12-15
    (design decision 31), after a count of the requests of v0.2.1.
30. When the answer of the last search of a deepening holds a `metadata` that is not an
    object, the server shall fail the call with `API Error: Retrieval query failed: metadata
    of the answer is not an object`. v0.2.1 raises on it after the loop ran and answers a
    standard retrieval, a second call to RAGFlow, without deepening metadata.
31. `queries_used` shall hold the query of every search that was sent, and `searches_run`
    shall be its length. A refined query that fails the validation of a query is in the log
    only. v0.2.1 lists a refined query from the moment it is given, before its search is
    sent.
32. The server shall answer a request other than `ping` that arrives before `initialize` with
    the error of the protocol that the SDK gives for it (invalid parameters), and shall go
    on serving: the server waits for `initialize` and answers the next request as usual.
    v0.2.1 exits with code 1. A client that follows the MCP specification sends no such
    request. The owner took the decision on 2026-12-16 (design decision 35).
33. When a read of stdin fails, the server shall log it at ERROR and end the stream as the
    end of stdin does, so it exits with code 0 (criterion 9.3). v0.2.1 exits with code 1
    after `Server error: ...`. The owner took the decision on 2026-12-16 (design decision
    36).

### Requirement 9: Process, logging and shutdown

**Objective:** As a user, I want a quiet and safe local process, so that logs help without
exposing secrets or breaking the protocol.

#### Acceptance Criteria

1. The server shall write all log output to stderr at level INFO by default.
2. The server shall never log an API key, a Cloudflare secret or a provider key. It shall replace
   the value of a setting whose name contains, ignoring case, `api_key`, `token`, `password`,
   `secret`, `key` or `authorization` with `[REDACTED]`, and shall replace any logged text that
   contains `bearer `, `token ` or `key=` with `[REDACTED]`.
3. When stdin reaches its end, the server shall stop and exit with code 0.
4. When the server receives an interrupt, it shall log `Server shutdown requested` and exit with
   code 0.
5. The server should accept `RUST_LOG` to change the log level; when it is unset the level shall
   be INFO.

### Requirement 10: Test parity and evidence

**Objective:** As the owner, I want evidence that the port behaves like v0.2.1, so that I can cut
over without checking by hand.

#### Acceptance Criteria

1. Every scenario of the 28 tests of v0.2.1 shall have a Rust test with the same outcome. Test 11
   of the mapping in `research.md` is replaced by the provider tests under deepening.
2. The server's HTTP behavior shall be tested against a fake RAGFlow that runs on localhost inside
   the test process and checks path, query string, JSON body, headers, pagination and error
   statuses.
3. The server's MCP behavior shall be tested through an in-process MCP session that runs
   `initialize`, `tools/list` and `tools/call`, not only by calling handler functions.
4. RAGFlow responses shall be captured from the owner's instance and kept as fixtures with their
   text replaced. The tool list and the tool results that v0.2.1 produces for those responses
   shall be recorded from v0.2.1 and asserted by the Rust tests.
5. Tests shall not reach the network, a real RAGFlow or a real provider.
6. The tests shall pass natively on Windows x86-64, macOS arm64 and Linux x86-64.
7. The server shall add tests for the behavior v0.2.1 does not test: validators, document matching,
   retrieval defaults, the rule that no reranking is sent, the document filter, document
   pagination, dispatcher text, redaction and the stdio lifecycle.
8. Deepening shall be tested with the documented RAGFlow response shape against a fake provider,
   for each level: its steps, the early stop, the combined result of level 3, and the budget with
   a provider that hangs.
9. The tests shall replay the responses captured from the owner's RAGFlow release next to the
   shapes documented for RAGFlow v1.x, among them a failed reranked call with RAGFlow's message.
10. The release shall not wait for reranking: it is left out (criterion 8.24), and the cause of
    the failure on the owner's instance is noted in the task notes. When reranking is taken up
    again, this criterion returns as it was: before that release, reranking shall work on the
    owner's instance, a reranked retrieval shall have answered with `code` 0 there with a rerank
    model that works there, that reranked response shall be kept as a fixture, and no release is
    tagged while the criterion is open.

### Requirement 11: Build and continuous integration

**Objective:** As a maintainer, I want the Rust build checked on every change, so that `main`
stays releasable.

#### Acceptance Criteria

1. The crate shall live at the repository root with a committed `Cargo.lock` and a pinned
   toolchain file, and shall build on the stable channel.
2. `cargo fmt --check`, `cargo clippy -- -D warnings` and `cargo test` shall pass.
3. On every push to and pull request for `main`, CI shall run the three commands of criterion
   11.2 and a release build natively on three systems: Linux x86-64, Windows x86-64 and macOS
   arm64. Each system shall have its own job on a GitHub-hosted runner of that system, which
   builds and tests for its own system only: no job cross-compiles.
4. The existing Python CI job shall keep running until cutover. The Rust jobs shall run on GitHub
   only: each shall carry the guard `github.server_url == 'https://github.com'`, so that no Gitea
   runner picks up a job for a system or a toolchain it does not have.
5. The Linux job shall produce LLVM source-based coverage with `cargo llvm-cov` and upload it to
   Codecov.
6. A RustSec advisory check shall run on push, pull request and weekly, and shall fail on a known
   vulnerability.
7. CodeQL shall scan through the default setup of the repository, with the languages `rust` and
   `actions`, and no custom CodeQL workflow shall be kept. Until 2026-12-16 this criterion
   asked for the advanced workflow with `python` until cutover and `rust`, and a disabled
   default setup (decision 6); the owner replaced that in a menu on 2026-12-16 (design
   decision 37), after the default setup had scanned Rust and `python` had left the
   repository.
8. Dependabot shall watch the `cargo` ecosystem under the existing policy, and every GitHub
   Action shall stay pinned to a commit.
9. CI should cache the Cargo home and the build directory between runs.
10. The crate shall carry the MIT license: a `LICENSE` file at the repository root and the
    `license` field in `Cargo.toml`. The Python package metadata shall name the same license
    until cutover.
11. After cutover, no workflow shall run on Gitea (criterion 13.7).
### Requirement 12: Release

**Objective:** As a user without a Rust toolchain, I want a ready-made binary, so that I can
install the server by downloading a file.

#### Acceptance Criteria

1. When a tag `v*` is pushed, the release workflow shall run the tests and then build release
   binaries natively on GitHub-hosted runners for Linux x86-64, Windows x86-64 and macOS arm64:
   one job per system, each running the tests and the release build of its own system, with no
   cross-compilation.
2. The release workflow shall publish the binaries as one archive per system, together with a
   `SHA256SUMS` file, to the GitHub Release, and shall keep the manual dispatch that takes a tag.
   Every job of the workflow shall carry the guard `github.server_url == 'https://github.com'`.
3. The binary for macOS x86-64 shall be built natively on demand: a manual dispatch with a tag
   and the Intel macOS switch runs a job on a self-hosted Intel macOS runner, which the owner
   brings online for that run, and that job adds its archive and checksum line to the release of
   the tag. An automatic release shall not wait for it.
4. From cutover on, the release workflow shall publish no wheel and no source distribution. Until
   cutover, the Python release for GitHub and Gitea stays as it is.
5. A published binary shall run without Python, uv or a checkout, and shall find `config.json` by
   the rule of criterion 2.1.
6. The Linux binary shall be built on the oldest Ubuntu image that GitHub offers, so that it runs
   on older distributions. The macOS binaries shall be ad-hoc signed. Each archive shall hold the
   binary and the `LICENSE` file.
7. The release workflow shall run on GitHub only. From cutover on, nothing is published to Gitea.

### Requirement 13: Cutover and documentation

**Objective:** As the owner, I want one clean handover, so that the repository holds one
implementation and the documentation matches it.

#### Acceptance Criteria

1. The Python implementation shall be removed in a single commit, after the evidence of
   Requirement 10 exists. `main` shall build and pass its tests before and after that commit.
2. That commit shall remove `src/ragflow_claude_mcp/`, `tests/test_server.py` and
   `tests/__init__.py`, `pyproject.toml`, `uv.lock`, `.python-version`, `.coveragerc`, `.dagger/`,
   `dagger.json`, the Bandit workflow, the Python steps of the test workflow, the `uv` entry of
   Dependabot, the Gitea release step and the `github.server_url` guards. The directory `tests/`
   stays: it holds the Rust integration tests.
3. `README.md` shall describe the binary install for Claude Desktop, Codex CLI and Antigravity
   CLI, with the binary as the command, for the three systems of the automatic release and the
   on-demand binary for macOS x86-64; the Rust development commands; the changes of
   Requirement 8; and the MIT license.
4. `CONTRIBUTING.md` shall name the Rust checks that replace the uv and pytest commands.
5. `CHANGELOG.md` shall have an entry for the release that lists the changes of Requirement 8.
6. The work shall land on `main` directly with SSH-signed commits, as `AGENTS.md` requires.
7. After cutover, no workflow shall run on Gitea.
