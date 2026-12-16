# Research: agent-setup

## Summary

The spec adopts the installer of mmhmem, its spec `reliable-installers` and its code under
`src/setup/`. The research answered four questions: what mmhmem built and how it behaves;
what this crate has today; which libraries are needed, at which versions; and where the two
differ, so that the design names each difference. Three maps were made by reading the
code of mmhmem (the installer, the updater, the worker model) and this crate. Nothing was
changed in either repository.

Findings:

- The installer of mmhmem is one `setup` subcommand: one controller (`ui/flow.rs`) and
  three front ends (a full-screen menu, numbered prompts, a run without a terminal).
  `Flow::confirm` is the only call that writes. A plan is built once, reviewed and applied
  unchanged; a failed check restores the files of the agent.
- Its updater refuses a download unless `SHA256SUMS.sig` is a signature of `SHA256SUMS` by
  a key built into the binary, and the archive carries a signature and matches the signed
  list. An empty list of keys refuses every download.
- The worker model of mmhmem is optional and is never written by `setup`: `setup` prints
  how to set it, and `mmhmem update` asks for it. A ping at the resume of a session prints
  `Worker model (…): OK`.
- This crate parses no argument, has no base URL for the model, and publishes unsigned
  archives with `SHA256SUMS`.
- The server sends every call of query deepening with a JSON schema as the response
  format, so a plain ping would not tell whether a model works for deepening.

## 1 The reference: mmhmem

Paths are relative to `D:\Source\mmhmem`.

### 1.1 The entry

`src/main.rs` dispatches on the first argument: `--version` and `-V` print the version;
`--help` and `-h` print the commands; `setup` and `update` parse the arguments after them
in pairs (`--bootstrap <tag>`, `--release-dir <dir>`, `--restarted <tag>`,
`--updated-from <tag>`); anything else is refused. `update` refuses `--bootstrap`. Exit
codes: 0 for success; 1 for an unknown subcommand, no home folder, a bad `--release-dir`,
no terminal, no agent found, a failed check, an update refused or failed; 2 for a bad
argument and for a cancel before the confirm. There is no `check`, `remove` or `status`
subcommand: check and remove are actions of the home screen.

### 1.2 The flow of `setup`

The mode is chosen by `detect_mode`: no terminal on stdin or on stdout gives `NoTerminal`;
`TERM=dumb` gives the fallback; otherwise the menu, which falls back to the prompts when
the raw mode cannot be entered. `Flow::load` writes nothing: it loads the record, resolves
an interrupted change in memory, computes the notes of drift and detects every agent. The
screens are Home, the selection of the agents, the features, the plan with its review, the
progress. `Flow::confirm` applies the plan, runs the check and finishes the record. Without
a terminal, `fallback_default.rs` installs every detected agent with the default features
and never removes or updates anything.

### 1.3 The agents

The trait `Agent` has `detect`, `features`, `plan`, `feature_problems`, `check`,
`plan_remove` and `pending_steps`. Each entry runs `<binary> stdio`.

| Agent | Detected by | File and entry |
|---|---|---|
| Claude Code | `claude` on `PATH`, `~/.claude`, or `$CLAUDE_CONFIG_DIR` | `~/.claude.json`: `mcpServers.mmhmem` with `type`, `command`, `args`; managed keys `type`, `command`, `args` |
| Claude Desktop | the profile folder (`%APPDATA%\Claude`, the Store package under `%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude`, `~/Library/Application Support/Claude`, `~/.config/Claude`) | `claude_desktop_config.json`: `mcpServers.mmhmem` with `command`, `args`; a missing file is created as `{}\n`; several profiles are a problem until one is chosen |
| Codex | `codex` on `PATH`, `$CODEX_HOME`, `~/.codex` | `config.toml`: `[mcp_servers.mmhmem]` through `edit::toml::set_table`, with a `McpServerEntry` that has `command`, `args` and `env` |
| OpenCode | `opencode` on `PATH`, `$XDG_CONFIG_HOME/opencode`, `~/.config/opencode` | `opencode.json` or `opencode.jsonc`: `mcp.servers.mmhmem` with `type: "local"` and `command: [<binary>, "stdio"]`; an entry in both files is `DuplicateEntry` |
| Antigravity | `agy` on `PATH`, `~/.gemini/antigravity-*` | `~/.gemini/config/mcp_config.json`: `mcpServers.mmhmem` with `command`, `args` |

Every edit is a leaf-key edit of the entry of mmhmem in a `FileChain`; `missing_parents` is
recorded so that a removal prunes only the parents mmhmem created. The functional check
reads the registration back, starts the binary over stdio through the client of `rmcp`
(`TokioChildProcess`), runs `initialize`, `tools/list` against ten names and one call of
`status`, then the command of the agent (`claude mcp get mmhmem`, `codex mcp list --json`,
`opencode mcp list`, `agy mcp list`), each with a timeout; the output is never shown.

### 1.4 The record

`install.json` in `$XDG_STATE_HOME/mmhmem` (else `~/.local/state/mmhmem`) on Linux,
`~/Library/Application Support/mmhmem` on macOS and `%LOCALAPPDATA%\mmhmem` on Windows,
with the backups in `backups/<run>/` beside it. Shape: `InstallRecord { schema: 1, release,
binary { path, sha256 }, path_entry, worker_configured, managed, agents }` and
`AgentRecord { features, managed, pending_user_steps, last_check, skipped }`. Each change
is journaled: backup, `applying` and save, write, `done` and save. The drift compares a
normalized hash of each entry with the recorded one: `Unchanged`, `Changed`, `Missing` or
`Unreadable`. An edit elsewhere in a shared file is not drift.

### 1.5 The updater

`release.rs` refuses an empty list of keys before any request (`NoTrustedKeys`), looks the
newest release up through the GitHub API and, only if that fails, through the redirect of
`releases/latest`; the tag must be a stable `vX.Y.Z`. Both small files (`SHA256SUMS` and
`SHA256SUMS.sig`) are read into memory; the signature is verified with `zipsign_api`
(`read_signatures`, `Prehash::calculate`, `find_match`, the context `SHA256SUMS`); the hash
of the archive is parsed from the verified bytes. The `self_update` builder is set to
`verifying_keys(keys)`, `checksum_from_asset("SHA256SUMS")` and `verify_archive(gate)`,
with a gate before the extraction that compares the name and the hash again. The binary is
replaced in place, the mode is `0755` on Unix, and the record gets the release and the
hash. Every text of a refusal ends with `Nothing was changed.`

The embedded key: `release_keys.rs` holds `RELEASE_PUBLIC_KEYS: &[[u8; 32]]`. Its comment
says the list is empty; the list holds one real key. A second key can come at compile time
through `MMHMEM_E2E_RELEASE_PUBLIC_KEY` with the feature `e2e-release-key`; such a binary
carries the marker `mmhmem-e2e-release-key-build`, and the publish script refuses it.

The notice of an update: a cache `<data dir>/update-check.json` with `checked_at` and
`newest_tag`, refreshed once in 24 hours by a thread in the background, turned off by
`MMHMEM_NO_UPDATE_CHECK`. The server shows it only in the result of
`session_resume_or_handoff`, never in serve mode: `mmhmem <tag> is available (installed:
<version>). To update, run in a terminal: mmhmem update`.

### 1.6 The worker model

`.mmhmem.json` (global `%USERPROFILE%\.mmhmem.json`, project `./.mmhmem.json`) holds
`worker_model`, `worker_api_url` and `worker_api_key`; the environment has `WORKER_MODEL`,
`WORKER_API_URL` and `WORKER_API_KEY`, and wins over the files. A missing model is never an
error: the read hook passes every read, and a summary that needs the model gives an error
that names `WORKER_MODEL`. `setup` never writes a model and never pings the endpoint: it
prints the lines to add, with the models that `/api/tags` of a local server lists. The
prompt that writes one is in `mmhmem update`. The ping runs at the resume of a session.

### 1.7 The release pipeline

The publish job runs on `windows-latest` in the `release` environment, which requires an
approval. `scripts/publish-ci-release.ps1` opens the signing (it fails without the key),
requires a green CI run and a green end-to-end run for the commit of the tag, signs each
archive in place, renders the two installers with the hashes of the signed archives, writes
`SHA256SUMS`, signs it, verifies it and uploads. The private key is the base64 of the
64-byte file that `zipsign gen-key` makes; it is the secret of the environment. The public
key is derived with `zipsign gen-key --extract` and must match a key parsed from
`release_keys.rs`, or publishing is refused.

## 2 This crate today

- `src/main.rs` reads no argument and has no CLI crate. The version is
  `env!("CARGO_PKG_VERSION")` only.
- `src/config.rs` reads `RAGFLOW_BASE_URL`, `RAGFLOW_API_KEY`, the two Cloudflare Access
  values, `PROVIDER`, `DSPY_MODEL`, `OPENAI_API_KEY`, `OPENROUTER_API_KEY`,
  `OPENROUTER_SITE_URL` and `OPENROUTER_SITE_NAME` from `config.json` (or the file that
  `RAGFLOW_CONFIG_PATH` names) and from the environment. A variable that is set wins over
  the file, even when empty. `load_settings` fails without the two RAGFlow values.
- `src/deepening/llm.rs` picks the API base from `API_BASE_OF` (`openai`, `openrouter`);
  `LlmProvider::with_endpoint` overrides it for the tests; `complete_json` sends the schema
  of the prompt as `response_format`.
- The README documents three clients (Claude Desktop, Codex, Antigravity), each with
  `RAGFLOW_CONFIG_PATH`. The configuration carries no key: the secrets stay in the file.
- `release.yml` publishes `ragflow-claude-mcp-<version>-<target>.zip` or `.tar.gz` with the
  binary and `LICENSE`, and a `SHA256SUMS` made of one line per archive. Nothing is signed;
  the macOS binary has an ad-hoc signature of `codesign` only. The Intel macOS binary comes
  from a self-hosted runner on demand and re-makes `SHA256SUMS`.
- `tests/binary.rs` starts the binary with no argument and asserts that stdout holds
  nothing but JSON-RPC. Its helpers are private to the file.
- Decision 5 of `rust-rewrite` leaves the shell scripts untouched and calls a port to
  a subcommand a new spec. Its table of allowed dependencies says that anything else needs
  a line in the table.

## 3 The differences the design names

| Topic | mmhmem | This spec | Why |
|---|---|---|---|
| values to enter | none required; the worker is optional | the RAGFlow address and key are required; the model is optional | the server cannot answer without them |
| without a terminal | installs the default selection | installs only with the RAGFlow values in the environment | nothing can be asked |
| features, hooks, skills, instructions | part of the selection | none; the entry only | out of scope |
| the call of the check | `status` | `ragflow_list_datasets`, with an outcome `pending` | RAGFlow is a remote server |
| the test of the model | none in `setup`; a ping at the resume | one `complete_json` through the provider | deepening needs a JSON schema |
| an install made by hand | `adopt*.rs` scans the places of the old installers | an identical entry is kept and recorded | there was no installer here; the README shows one entry |
| names of the assets | `mmhmem-<tag>-<triple>` | `ragflow-claude-mcp-<version>-<target>` | `release.yml` as it is; 0.3.0 ships with it |
| Linux target | `x86_64-unknown-linux-musl` | `x86_64-unknown-linux-gnu` | decision 17 |
| the record | `features`, hooks, `worker_configured` | `settings_file` instead | the selection has one kind |
| the notice | in the result of a tool | a line in the log on stderr | the results of the tools are compared with v0.2.1 |
| the scripts | PowerShell | the same, adapted | no Python here |

## 4 The libraries

Each version is the pin of mmhmem's `Cargo.toml`, read on 2026-12-16. Task 1.2 adds them,
reads what each pulls in and records it here. The source of `self_update` 1.3.3 is not in
the local cargo home today: what the research says about its embedded signature and its
checksum asset comes from the module docs and the builder calls of mmhmem, not from the
crate.

| Crate | Pin in mmhmem | Used for | Known |
|---|---|---|---|
| `self_update` | `=1.3.3`, no default features, with `reqwest`, `rustls`, `github`, the tar and zip formats, `signatures`, `checksums` | the lookup, the download, the replace | its feature `reqwest` reuses the `reqwest` of the crate in mmhmem; to read in task 1.2 |
| `zipsign-api` | `=0.2.2`, `verify-tar`, `verify-zip`; the sign features for the tests | the detached signature, the signature in the archive | used as mmhmem's `release_sums.rs` and `release_fixtures.rs` do |
| `jsonc-parser` | `=0.34.0`, `cst` | JSON and JSONC edits | the API of `edit/json.rs` of mmhmem |
| `toml_edit` | `=0.25.18` | TOML edits | the API of `edit/toml.rs` of mmhmem |
| `ratatui`, `crossterm` | `=0.30.2`, `=0.29.0` (`use-dev-tty` on macOS) | the menu | `TestBackend` for the tests |
| `winreg`, `windows-sys` | `=0.56.0`, `=0.61.2` | `PATH`, the access list, `ReplaceFileW`, the list of processes | the features named in the table of the design |
| `tempfile`, `fs-err`, `similar`, `which`, `etcetera`, `self-replace`, `indicatif` | `=3.27.0`, `=3.3.2`, `=3.2.1`, `=8.0.6`, `=0.11.0`, `=1.5.1`, `=0.18.6` | writing, errors, the diff, `PATH`, the home, the self-delete, a pin | `indicatif` is not used by the code of mmhmem; it is pinned for `self_update` |
| `httpmock`, `zip` | `=0.9.0`, `=9.3.0`, development | the fake GitHub, the archives of the tests | as mmhmem's dev-dependencies |
| `sha2` | `=0.11.1` | SHA-256 | this crate has no crate for hashes today |

Not adopted: `insta` (the tests assert the rendered text), `assert_fs` (the tests use
`tempfile`), `anyhow` (errors are types of the module).

## 5 The setting `LLM_BASE_URL`

- `API_BASE_OF` is a constant table; `LlmProvider::with_endpoint` exists for the tests and
  proves that a base of localhost works with the client.
- `OpenAIConfig::with_api_base` takes any base; `async-openai` adds `/chat/completions`.
- The name: `OPENAI_BASE_URL` misleads when the provider is OpenRouter or a local model;
  `DSPY_API_BASE` names a library that is gone; `LLM_BASE_URL` matches
  `RAGFLOW_BASE_URL`, which is also a base without the path of the API.
- To settle in task 2.2: what `async-openai` sends as `Authorization` when the key is
  empty. The test asserts that the call succeeds against the fake provider and does not
  assert the header.

## 6 The release signing with zipsign

- `zipsign sign <zip or tar> --context <name> --force --output <temp> <archive> <key>`
  adds the signature to the archive; the hash of the archive changes with it, so the
  archives are signed before the sums are made.
- `zipsign sign separate --context SHA256SUMS --force --output SHA256SUMS.sig SHA256SUMS
  <key>` makes the detached signature.
- `zipsign gen-key <key> <pub>` makes the pair; `--extract` derives the public key from
  the key file. The key file has 64 bytes; the secret on GitHub is its base64.
- To settle in task 6.2: the message of `tar -xzf` on an archive with the signature
  appended, on the three systems.

## 7 Corrections to the first brief

Five assumptions of the research brief were wrong, and the spec is written without them:

1. `DISABLE_AUTOUPDATER` is a variable of Claude Code that mmhmem writes into
   `~/.claude/settings.json`; it does not turn the updater of mmhmem off.
2. `Worker model (…): OK` is printed by `session_resume_or_handoff`, not by `status`.
3. The list of the embedded keys of mmhmem is not empty, although its comment says so.
4. The `AGENTS.md` of mmhmem has nothing on the worker model or on the install; that is in
   its README and its `docs/`.
5. The steps of `self_update` were known from mmhmem's code, not from the crate (section 4).

## 8 What the tasks settle

| Task | Question |
|---|---|
| 1.1 | the file, the entry and the command of each of the five agents, against the installed version or the current documentation; in particular the key `environment` of OpenCode and the file of Antigravity |
| 1.2 | the versions and the transitive packages of the crates; that the features `client` and `transport-child-process` of `rmcp` pull no `chrono`; which `reqwest` `self_update` needs |
| 2.2 | the header `Authorization` with an empty key |
| 6.2 | `tar -xzf` on a signed archive |
| 9.1 | which commands of the agents a hosted runner can run |

## References

- mmhmem: `.kiro/specs/reliable-installers/` (brief, requirements, design, research,
  tasks, validation); `src/main.rs`; `src/setup/` (`mod.rs`, `ui/`, `agents/`, `edit/`,
  `plan*.rs`, `record*.rs`, `release*.rs`, `check*.rs`, `verify.rs`, `fsx.rs`,
  `user_path.rs`); `deploy/bootstrap/`; `scripts/` (`publish-ci-release.ps1`,
  `sign-release-assets.ps1`, `package-release-archives.ps1`, `render-bootstraps.ps1`,
  `e2e-run.ps1`); `.github/workflows/` (`release.yml`, `installer-e2e.yml`,
  `published-install.yml`); `docs/` (`release-signing.md`, `installation.md`,
  `configuration.md`); `src/services/update_check.rs` and `worker.rs`; `Cargo.toml`.
- This crate: `src/main.rs`, `src/config.rs`, `src/deepening/llm.rs`, `src/error.rs`,
  `tests/binary.rs`, `.github/workflows/release.yml`, `README.md`, `CHANGELOG.md`,
  `CONTRIBUTING.md`, `.kiro/specs/rust-rewrite/`, `.kiro/handover.md`.
