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

Each version was the pin of mmhmem's `Cargo.toml`, read on 2026-12-16. Task 1.2 added the
crates and kept every version but three, which the table gives with the reasons (section
10). What this section says about the embedded signature and the checksum asset of
`self_update` comes from the module docs and the builder calls of mmhmem, not from the
crate; the source of the version that is pinned is in the local cargo home since task 1.2,
to be read when `setup/release.rs` is written.

| Crate | Pin in mmhmem, and here when different | Used for | Known |
|---|---|---|---|
| `self_update` | `=1.3.3` in mmhmem, `=1.3.4` here (section 10), no default features, with `reqwest`, `rustls`, `github`, the tar and zip formats, `signatures`, `checksums` | the lookup, the download, the replace | its feature `reqwest` reuses the one `reqwest` 0.13.5 of the crate; its other dependencies are `flate2`, `http`, `log`, `regex`, `self-replace`, `semver`, `serde`, `serde_json`, `sha2`, `tar`, `tempfile`, `urlencoding`, `zip` and `zipsign-api` |
| `zipsign-api` | `=0.2.2` in mmhmem, `=0.3.0` here (section 10), `verify-tar`, `verify-zip`; the sign features for the tests | the detached signature, the signature in the archive | used as mmhmem's `release_sums.rs` and `release_fixtures.rs` do; it needs `ed25519-dalek`, `pem`, `base64` and `zip` |
| `jsonc-parser` | `=0.34.0`, `cst` | JSON and JSONC edits | the API of `edit/json.rs` of mmhmem |
| `toml_edit` | `=0.25.18` | TOML edits | the API of `edit/toml.rs` of mmhmem |
| `ratatui`, `crossterm` | `=0.30.2`, `=0.29.0` (`use-dev-tty` on macOS) | the menu | `TestBackend` for the tests |
| `winreg`, `windows-sys` | `=0.56.0`, `=0.61.2` | `PATH`, the access list, `ReplaceFileW`, the list of processes | the features named in the table of the design |
| `tempfile`, `fs-err`, `similar`, `which`, `etcetera`, `self-replace`, `indicatif` | `=3.27.0`, `=3.3.2`, `=3.2.1`, `=8.0.6`, `=0.11.0`, `=1.5.1`, `=0.18.6` | writing, errors, the diff, `PATH`, the home, the self-delete, a pin | `indicatif` is not used by the code of mmhmem; it is pinned for `self_update` |
| `httpmock`, `zip` | `=0.9.0`, `=9.3.0`, development | the fake GitHub, the archives of the tests | as mmhmem's dev-dependencies |
| `sha2` | `=0.11.1` in mmhmem, `=0.11.3` here (section 10) | SHA-256 | the version `Cargo.lock` of `main` already held |

Not adopted: `insta` (the tests assert the rendered text), `assert_fs` (the tests use
`tempfile`), `anyhow` (errors are types of the module).

## 5 The setting `LLM_BASE_URL`

- `API_BASE_OF` is a constant table; `LlmProvider::with_endpoint` exists for the tests and
  proves that a base of localhost works with the client.
- `OpenAIConfig::with_api_base` takes any base; `async-openai` adds `/chat/completions`.
- The name: `OPENAI_BASE_URL` misleads when the provider is OpenRouter or a local model;
  `DSPY_API_BASE` names a library that is gone; `LLM_BASE_URL` matches
  `RAGFLOW_BASE_URL`, which is also a base without the path of the API.
- Settled in task 2.2, with the fake provider: `OpenAIConfig` always adds an
  `Authorization` header of `Bearer {key}`, so with an empty key the request carries
  `Authorization: Bearer` and nothing after the word. A server that needs no key ignores
  the header; one that needs a key refuses it, as it should. The test asserts the header as
  it arrives. Omitting the header would need a `Config` of the crate's own, which names the
  type of the key of `secrecy`, a dependency the design does not allow.
- `OpenAIConfig::new()` reads four variables of the process (`OPENAI_BASE_URL`,
  `OPENAI_API_KEY`, `OPENAI_ORG_ID`, `OPENAI_PROJECT_ID`). The provider sets all four from
  the settings right after, so the environment of the process reaches no request.

## 6 The release signing with zipsign

The commands below were run with `zipsign` 0.3.0 on Windows on 2026-12-16 (task 1.3) with a
throwaway key. The guide of the owner is `RELEASE_SIGNING.md`.

- `zipsign sign <zip or tar> --context <name> --force <archive> <key>` adds the signature to
  the archive in place: the tool writes a temporary file in the folder of the output and
  replaces the archive with it, so the publisher needs no copy. `--output` is optional. The
  hash of the archive changes (241 to 321 bytes for a small zip), so the archives are signed
  before the sums are made.
- `zipsign sign separate --context SHA256SUMS --force --output SHA256SUMS.sig SHA256SUMS
  <key>` makes the detached signature: 80 bytes, a header and one signature of 64 bytes.
- `zipsign verify <zip or tar> --quiet --context <name> <archive> <pub>` exits 0 and prints
  `OK` without `--quiet`. `zipsign verify separate --quiet --context SHA256SUMS SHA256SUMS
  SHA256SUMS.sig <pub>` does the same for the sums. The order of the files is the input, the
  signature, then the key.
- The context is part of what is signed. Without `--context` it is the file name of the
  input: for a file named `SHA256SUMS`, a signature made without the option is
  byte-identical to one made with `--context SHA256SUMS`. Another context, another key, a
  changed list and a changed or unsigned archive all end with exit 1.
- `zipsign gen-key <key> <pub>` makes the pair: a key file of 64 bytes (88 characters in
  base64) and a public key of 32 bytes. It refuses to overwrite a file that exists.
  `zipsign gen-key --extract --force <key> <pub>` derives the public key from the key file
  and gives the same 32 bytes. The publisher uses it to refuse a key that is not built in.
- A signed `.tar.gz` lists and unpacks with `tar -tzf` and `tar -xzf` without a message, and
  a signed `.zip` with `Expand-Archive`; the unpacked file is intact. That settles the
  question of task 6.2 for Windows; the end-to-end job shows the other two systems.
- The lines of `SHA256SUMS` are sorted by file name. A line starts with the hash, so a sort
  of the lines sorts by hash: the publisher of task 6.3 sorts by the name, as `release.yml`
  does today with `sort -k 2`.
- The command calls `read_signatures`, `Prehash::calculate`, `find_match`,
  `gather_signature_data`, `copy_and_sign_zip` and `copy_and_sign_tar` of `zipsign-api`
  0.3.0. These are the names mmhmem calls in 0.2.2, so `release_sums.rs` of task 6.4 can
  follow its code.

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

Task 1.1 settled its question on 2026-12-16 (section 9), and task 1.2 its three (section
10). The others:

| Task | Question |
|---|---|
| 6.2 | `tar -xzf` on a signed archive on Linux and macOS (settled for Windows in task 1.3) |
| 9.1 | which commands of the agents a hosted runner can run |

## 9 The agents, confirmed on 2026-12-16 (task 1.1)

Each command ran on the machine of the owner against the installed version, in an
isolated home (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `USERPROFILE` for `agy`) or, for the
project scope of OpenCode, in a temporary folder. No configuration of an agent was
changed. The server of the probe was the release binary with a settings file that does
not exist, which the server accepts until its first tool call.

| Agent and version | What the command writes | The command of the check and its answer |
|---|---|---|
| Claude Code 2.1.317 | `claude mcp add -s user ragflow -e RAGFLOW_CONFIG_PATH=<file> -- <binary>` answers `Added stdio MCP server ragflow ... to user config` and writes into `~/.claude.json` the entry `{"type": "stdio", "command": "<binary>", "args": [], "env": {"RAGFLOW_CONFIG_PATH": "<file>"}}`. The file also gains keys of Claude Code itself (`firstStartTime`, `machineID`, `userID`, ...) and a copy under `backups/`. The default scope is `local`, under `projects` of the folder; the entry of the installer is the user scope, at the top level | `claude mcp get ragflow` answers `Scope: User config`, `Status: ✔ Connected`, `Type: stdio`, `Command:`, `Args:` and `Environment:`; it starts the server for the check |
| Codex 0.177.4 | `codex mcp add ragflow --env RAGFLOW_CONFIG_PATH=<file> -- <binary>` answers `Added global MCP server 'ragflow'` and writes `<CODEX_HOME or ~/.codex>/config.toml` with `[mcp_servers.ragflow]` and `command = "<binary>"`, a blank line, and `[mcp_servers.ragflow.env]` with `RAGFLOW_CONFIG_PATH = "<file>"`. No `args` and no `enabled` are written | `codex mcp list --json` answers an array; the entry has `name`, `enabled: true`, `transport: { type: "stdio", command, args: [], env }`, `startup_timeout_sec`, `tool_timeout_sec` and `auth_status`. It reports no connection. `codex mcp get ragflow` masks the values (`RAGFLOW_CONFIG_PATH=*****`); `codex mcp list --json` does not, so it is read in memory only |
| OpenCode 2.4.4 | `opencode mcp add ragflow --env RAGFLOW_CONFIG_PATH=<file> -- <binary>` writes the entry into `opencode.json` of the folder (the project scope); with `--global` into `~/.config/opencode/opencode.json` or `opencode.jsonc`. The entry is `{"type": "local", "command": ["<binary>"], "environment": {"RAGFLOW_CONFIG_PATH": "<file>"}}`. There is no subcommand to remove a server | `opencode mcp list` printed `No MCP servers configured` on the first call and `✓ ragflow        connected` six seconds later: the commands of OpenCode 2.x talk to a background service that starts the servers after the first answer. The check polls until the server shows as connected or 30 seconds pass, and the handshake stays the primary proof |
| Antigravity 1.5.9 | `agy mcp add --type stdio --env RAGFLOW_CONFIG_PATH=<file> ragflow <binary>` answers `Added MCP server "ragflow" (stdio)` and writes `~/.gemini/config/mcp_config.json` with the entry `{"command": "<binary>", "disabled": false, "env": {"RAGFLOW_CONFIG_PATH": "<file>"}}`. No `args`. `agy mcp remove ragflow` leaves `{"mcpServers": {}}` | `agy mcp list` answers a table `NAME TYPE STATUS COMMAND/URL` with the row `ragflow  stdio  enabled  <binary>`, or `No MCP servers configured.`. It reports no connection |
| Claude Desktop | no command. On this machine Claude Desktop is the package of the Store: its profile is `%LOCALAPPDATA%\Packages\Claude_pzs8sxrjxfjjc\LocalCache\Roaming\Claude` and holds `claude_desktop_config.json`; `%APPDATA%\Claude` does not exist. The entry is the one of the README: `command` and `env`, no `args` | none; restarting Claude Desktop is a step left to the user |

Corrections to the design, made in the same commit as this section:

1. The entries follow the commands. `args` is written only for Claude Code, whose command
   writes it; `codex mcp add` and `agy mcp add` write none. An `args` found elsewhere is
   removed, because the server takes no argument. Criterion 4.1 names this.
2. The entry of Antigravity has `disabled: false`, as its command writes it.
3. The entry of Claude Desktop has no `args`, as the README shows.
4. The check of OpenCode polls `opencode mcp list`; the check of Codex reads that the
   server is listed, enabled and has the planned command.
5. Claude Code keeps its own copy of `~/.claude.json` under `backups/` before it writes.
   The backups of the installer stay in their own folder.

`ragflow_list_datasets` takes no argument: `list_datasets(&self)` has no parameters and
sends only `GET /api/v1/datasets`.

Side effects of OpenCode to keep in mind: its background service was running before the
probe and after it, and it holds the handle of the folder of the probe, so an empty folder
stays under the temporary directory until that instance unloads. The installer must not
wait for the output of a command of OpenCode to close.

## 10 The libraries, pinned on 2026-12-16 (task 1.2)

`Cargo.toml` declares the crates of the table in the design, and `Cargo.lock` was resolved
once: 390 packages in place of 261 (371 names in place of 249). No version that the lock of
`main` held is gone.

Three pins differ from mmhmem, each for a reason of this repository:

| Crate | mmhmem | Here | Why |
|---|---|---|---|
| `sha2` | `=0.11.1` | `=0.11.3` | `Cargo.lock` of `main` already held 0.11.3; the pin of mmhmem would have downgraded `sha2` and `digest`, which `AGENTS.md` forbids. `self_update` takes any 0.11 |
| `zipsign-api` | `=0.2.2` | `=0.3.0` | 0.2.2 needs `ed25519-dalek` 2, which needs `curve25519-dalek` 4.1.3. RUSTSEC-2026-0620 of 2026-11-29 covers that version, and the audit job of this repository fails on any advisory. 0.3.0 needs `ed25519-dalek` 3, which needs `curve25519-dalek` 5.1.0, the patched line. The features are the same: `verify-tar`, `verify-zip`, `sign-tar`, `sign-zip` |
| `self_update` | `=1.3.3` | `=1.3.4` | 1.3.4 is the first version that takes `zipsign-api` 0.3; its dependencies and its features are those of 1.3.3 |

mmhmem has `curve25519-dalek` 4.1.3 in its lock and runs no `cargo audit`.

What the resolution shows:

- `reqwest`: one version, 0.13.5, shared by `async-openai`, this crate and `self_update`.
  It is the only HTTP client that is built. `ureq` is in the lock because a lock resolves
  the optional dependencies of every feature, and no enabled feature of `self_update`
  builds it: `cargo tree --locked --target all -i ureq` prints nothing.
- `chrono`: none. The features `client` and `transport-child-process` of `rmcp` 3.14.0
  bring `serde_path_to_error`, `tokio-stream`, `tokio/process` and `process-wrap` 11.1.0,
  and nothing else.
- `windows-sys`: 0.61.2 for `winreg`, `etcetera`, `self-replace`, `tempfile` and `zip`,
  the version of the pin; 0.52.0 is the one `ring` needed before this task.
- `sha2`: one version, 0.11.3.
- A second `digest` line: 0.10.7, with `block-buffer` 0.10.4, `crypto-common` 0.1.7 and
  `cpufeatures` 0.2.17. It comes from `httpmock`, a development dependency, through
  `headers` 0.4.2 and `sha1` 0.10.7; no release binary carries it.
- `ed25519-dalek` 3.0.0 brings `curve25519-dalek` 5.1.0, `ed25519`, `signature`,
  `subtle`, `zeroize` and `sha2`; `zipsign-api` adds `pem` and `base64` 0.23.1.
- `indicatif` 0.18.6 is built only because the pin names it: no enabled feature of
  `self_update` uses it. It brings `console`, `portable-atomic`, `unit-prefix` and
  `web-time`.
- `zip` 9.3.0 brings `time` 0.3.55 (the date of an entry), `zopfli`, `crc32fast` and
  `typed-path`; `flate2` and `tar` come with `self_update`.

The other packages that gained a second version are `thiserror` and `thiserror-impl`
(1.0.69 beside 2.0.21, for other systems than Windows) and `nix` (0.31.4 for `zip`,
0.32.0 for `process-wrap`).

`cargo audit` on the new lock: 1651 advisories loaded, no vulnerability, no warning
(exit 0).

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
