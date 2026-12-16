# Changelog

## 0.4.0 - unreleased

- `--version` and `--help` print the version and the commands. An argument the
  binary does not know ends with code 2 and starts no server; without an
  argument the binary serves on stdio as before.
- `ragflow-claude-mcp setup` installs the server into the agents it finds on
  the computer, after a review of every change.
- The model for query deepening can be any OpenAI-compatible endpoint, named
  by `LLM_BASE_URL`.
- `ragflow-claude-mcp update` updates the program from a signed release and
  checks the agents again.
- Every release is signed and carries a one-line installer.

## 0.3.0 - 2026-12-16

The server is rewritten in Rust and ships as one binary for Linux x86-64,
Windows x86-64 and macOS with Apple silicon; the binary for macOS with
Intel is built on request. The Python implementation, its tooling, its
test and release jobs, the Bandit workflow and the Dagger module are
removed. No Python, uv or a checkout is needed to run the server.

Changes a client can see, each approved by the owner (Requirement 8 of
the rewrite spec):

- Query deepening works, with three distinct levels: level 1 is one
  analysis and one refined search, level 2 runs up to two passes, level 3
  up to three passes and a result combined from every search. A tool call
  has a budget of 60 seconds. In v0.2.1, deepening failed before its
  first provider call.
- Reranking is left out: neither retrieval tool has `use_rerank`, and a
  call that sends it retrieves without reranking.
- A RAGFlow answer with a `code` other than 0 is a failed call:
  `API Error: RAGFlow returned code {code}: {message}`.
- `similarity_threshold` 0 is sent as 0 (v0.2.1 sent 0.2).
- A missing or wrongly typed argument is a failed call with the message
  of its rule; a dataset or document ID with whitespace around it and a
  query without searchable characters are rejected.
- Characters outside ASCII come back as UTF-8, not as `\uXXXX` escapes.
- Listing, transport and configuration errors have their own texts, for
  example `API Error: Failed to list datasets: total is not a number` and
  `Configuration Error: RAGFLOW_API_KEY in <path> must be a string`.
- An unknown tool is answered by the MCP layer with an invalid-parameters
  error; a request before `initialize` gets the same error and the server
  goes on serving.
- The provider client ignores the proxy settings of the process, as the
  RAGFlow client does. A provider call that answers 429 or 5xx is
  repeated up to three times.

## 0.2.1 - 2026-10-25

- Refresh the dependency lock: aiohttp 3.14.5, MCP 1.30.0, certifi
  2026.10.23, multidict 6.9.1, PyJWT 2.15.1, filelock 4.2.4, and
  yarl 1.25.1. Retain urllib3 2.8.0, already present on main.
  These updates include or supersede the dependency updates in PR #22.
- Raise the aiohttp and MCP minimum versions to their security maintenance
  releases. Keep the locked MCP dependency on 1.x for this patch release.
- Fix Bandit's SARIF generation/upload order and remove duplicate scans and
  uploads. Pin Bandit 1.9.4 with its SARIF extra and add manual dispatch.
- Update GitHub Actions and pin all workflow action references to commits.
  Configure Dependabot for both uv and GitHub Actions. Routine version PRs
  are disabled for the owner's main-only workflow; security alerts remain active.
- Enforce the checked-in lockfile in test CI and Dagger tests.
- Run release tests and builds directly with uv on Python 3.12. The previous
  Dagger release path failed while loading its Python SDK, before project tests.
  Manual releases now check out the requested tag rather than the default ref.
- Isolate DSPy settings in OpenRouter configuration tests, restoring the
  previously skipped missing-key fallback test.
- Rewrite the README around a minimal first retrieval, with Claude Desktop,
  Codex CLI, and Antigravity CLI setup, data-flow guidance, and troubleshooting.

### Security review (2026-10-25)

GitHub reported 30 open Dependabot alerts and no open code-scanning alerts.
Some alerts still refer to versions older than the current lockfile, including
PyJWT and urllib3. Recheck alert reconciliation after the maintenance PR merges;
alerts have not been dismissed as part of this work.

An independent pip-audit scan identified additional filelock vulnerabilities,
addressed by the update to 4.2.4. After updating, the only remaining unique
advisory is DiskCache **GHSA-w8v5-vhqr-4h9v / CVE-2025-69872**. The audit feed
returns that advisory twice. DiskCache 5.6.3 is required by DSPy, and no fixed
version is listed. DSPy enables disk caching by default: another user able to
write to its cache directory can cause code execution through pickle loading.
Keep the DSPy cache private to the account running this application; do not
share or import untrusted cache directories. This release does not resolve or
suppress that advisory. The failed Dependabot run 39884110845 specifically
reported `security_update_not_found` for DiskCache.

At the start of the audit, Bandit's repository workflow was disabled due to
inactivity. It is re-enabled as part of this release. The advanced CodeQL workflow is
manually disabled; GitHub default CodeQL scanning is active. Do not enable both
CodeQL configurations without first choosing which configuration to retain.

### Validation

- Python 3.12: 28 tests passed, none skipped; coverage is 49%.
- Bandit 1.9.4: no findings; SARIF generated successfully.
- actionlint: no workflow errors.
- Wheel and source distribution build successfully.
- pip-audit: only the unresolved DiskCache advisory described above remains.
- Live RAGFlow/LLM integration, GitHub-hosted execution of the changed workflows,
  and Gitea runner compatibility have not been verified locally. Updated Node
  actions require a compatible runner runtime.
