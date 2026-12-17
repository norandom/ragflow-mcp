# Design: agent-setup

## Overview

The binary `ragflow-claude-mcp` gains two subcommands, `setup` and `update`, and one
setting, `LLM_BASE_URL`. Everything a user needs to install, check, update and remove the
server runs inside the binary, on Linux, Windows and macOS, from the same modules. Each
release adds two rendered scripts, `install.ps1` and `install.sh`, which download one
archive, compare its hash with the one built into them and start `ragflow-claude-mcp setup`.
The binary shows a menu, plans every change, shows the plan, applies it, proves that each
agent can reach the server and records what it did.

The design adopts the components, the record and the verification chain of mmhmem's spec
`reliable-installers`, reduced to what this server needs (no hooks, no skills, no routing
instructions). What is new against mmhmem is the settings file with values the server
needs, and the test of the model.

### Goals

- A user installs with one command on each system and edits no file.
- "Set up" means each agent reaches the server, and the installer checked it.
- No configuration file of an agent is broken; a failed check restores it.
- Every download is signed, and the binary refuses what it cannot verify.
- Started without arguments, the server behaves as in 0.3.0.

### Non-Goals

- New tools, a change to the result of a tool, a status or a resume tool.
- A skill, a plugin package, read hooks or routing instructions for the agents.
- Installing from a branch or a checkout (maintainers test with `--release-dir <dir>`).
- Package managers, a per-project install, a service or a daemon.
- The shell scripts at the repository root and under `scripts/legacy/`.
- A `remove` subcommand: removal is an action of `setup`, as in mmhmem.

## Boundary Commitments

### This Spec Owns

- `src/main.rs` (the dispatch) and `src/lib.rs` (the module roots, `help_text`).
- The module tree `src/setup/`.
- The setting `LLM_BASE_URL` in `src/config.rs` and its use in `src/deepening/llm.rs`.
- `deploy/bootstrap/`, the PowerShell scripts under `scripts/`, `RELEASE_SIGNING.md`.
- `.github/workflows/release.yml` and the new `.github/workflows/installer-e2e.yml`.
- `README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`.

### Out of Boundary

- `src/mcp/`, `src/ragflow/`, `src/cache.rs`, `src/validation.rs`, `src/error.rs`: read
  only (`TOOL_NAMES`, `redact`, the texts of `ToolError`).
- RAGFlow, the agents and their formats, the clients.
- The branch and signing workflow of the repository (`AGENTS.md`).

### Allowed Dependencies

The table of `rust-rewrite/design.md` stays and gets one line that points here. The crates
below are the ones mmhmem pins, at the same versions except in the three rows that say so,
and nothing else. A crate that is in neither table is not added. Task 1.2 confirmed each
version on 2026-12-16 and recorded what each pulls in (`research.md`, section 10).

| Crate | Pin and features | Used by | For |
|---|---|---|---|
| `sha2` | `=0.11.3`, the version `Cargo.lock` of `main` already held; the pin of mmhmem (`0.11.1`) would downgrade it | `setup/record*.rs`, `plan*.rs`, `release*.rs` | SHA-256 of files, entries and the binary |
| `tempfile` | `=3.27.0` | `setup/fsx.rs`, `release_local.rs` | atomic writes, the local release server |
| `fs-err` | `=3.3.2` | `setup/*` | IO errors that name the file |
| `jsonc-parser` | `=0.34.0`, `cst` | `setup/edit/json.rs` | JSON and JSONC edits that keep comments and order |
| `toml_edit` | `=0.25.18` | `setup/edit/toml*.rs` | TOML edits that keep comments and order |
| `similar` | `=3.2.1` | `setup/plan.rs` | the diff of the review screen |
| `which` | `=8.0.6` | `setup/agents/env.rs` | find the program of an agent on `PATH` |
| `etcetera` | `=0.11.0` | `setup/dirs.rs` | the home folder of the user |
| `self_update` | `=1.3.4` (mmhmem pins 1.3.3; 1.3.4 differs in the `zipsign-api` it needs), no default features; `reqwest`, `rustls`, `github`, `archive-tar`, `compression-tar-gz`, `archive-zip`, `compression-zip-deflate`, `signatures`, `checksums` | `setup/release.rs` | the release lookup, the signed download, the replace of the binary |
| `zipsign-api` | `=0.3.0` (mmhmem pins 0.2.2): its `ed25519-dalek` 3 uses a `curve25519-dalek` without RUSTSEC-2026-0620, so `cargo audit` stays clean; `verify-tar`, `verify-zip` | `setup/release_sums.rs` | the detached signature of `SHA256SUMS` |
| `indicatif` | `=0.18.6` | pulled in by `self_update`; pinned, not used | one version of it in `Cargo.lock` |
| `self-replace` | `=1.5.1` | `setup/plan_apply.rs`, `release.rs` | the deferred self-delete on Windows |
| `ratatui` | `=0.30.2`, `crossterm` | `setup/ui/app*.rs` | the full-screen menu |
| `crossterm` | `=0.29.0`, `use-dev-tty` on macOS | `setup/ui/app_term.rs` | raw mode, the alternate screen, the keys |
| `winreg` | `=0.56.0`, Windows | `setup/user_path.rs` | `HKCU\Environment\Path` |
| `windows-sys` | `=0.61.2`, Windows; `Win32_Foundation`, `Win32_Security`, `Win32_Security_Authorization`, `Win32_Storage_FileSystem`, `Win32_System_Diagnostics_ToolHelp`, `Win32_System_Threading`, `Win32_UI_WindowsAndMessaging` | `setup/fsx.rs`, `user_path.rs`, `running.rs` | the access list for the owner, `ReplaceFileW`, the list of processes, `WM_SETTINGCHANGE`; `Win32_Foundation` holds the types the other six need |
| `rmcp` | as pinned; `client` and `transport-child-process` added to the features of the runtime, `default-features = false` kept | `setup/check_session.rs` | the client of the functional check |

Development only: `httpmock =0.9.0`, `zipsign-api` with its sign features, `zip =9.3.0`,
as mmhmem does. `insta` is not adopted: the tests assert the rendered text. With the new
features of `rmcp`, `cargo tree --locked -i chrono` must find no package (handover, the
entry on a dev-dependency of a crate without default features).

### Revalidation Triggers

- An agent changes the format of its configuration or its check command.
- `self_update`, `zipsign-api`, `zipsign` or `ratatui` publish a new major version.
- The release workflow changes the names of its assets.
- `async-openai` changes the API of `OpenAIConfig`.
- GitHub changes the answers of its releases API.

## Architecture

### Existing Architecture Analysis

- `src/main.rs` reads no argument: the binary always serves on stdio.
- The settings come from `config.json` or from the environment, read by the server at its
  first tool call. The client configuration carries `RAGFLOW_CONFIG_PATH`.
- The provider of query deepening is `openai` or `openrouter`, each with a fixed API base
  (`API_BASE_OF` in `src/deepening/llm.rs`); only the model and the key are settings.
- A release publishes archives and `SHA256SUMS`; nothing is signed.
- No file outside the repository is written by the binary today.

### Architecture Pattern & Boundary Map

```mermaid
flowchart TD
    U([User]) -->|one line| B[Bootstrap script<br/>download, compare the hash, unpack]
    B -->|setup --bootstrap tag| S[setup]
    U -->|setup or update| S
    S --> M[Menu<br/>home, settings, agents, review]
    M -->|cancel| X[Nothing was changed.]
    M -->|confirm| P[Plan<br/>checked, then applied unchanged]
    P --> SF[Settings file, owner only]
    P --> AF[Agent configuration files]
    P --> R[Record<br/>journal and backups]
    P --> C[Check<br/>handshake, tools, RAGFlow]
    C -->|fail| RB[Restore the files of the agent]
    C -->|pass or pending| R
    S -->|update| V[Verify the release<br/>SHA256SUMS.sig, the archive]
    V -->|fails| X
    V -->|ok| BI[Replace the binary]
    BI --> C
    AF -->|entry with RAGFLOW_CONFIG_PATH| SRV[The server on stdio]
    SF --> SRV
```

### Technology Stack

- Rust, the pinned toolchain; the libraries of the table above.
- The client of `rmcp` for the functional check; `async-openai` through the provider of the
  server for the test of the model.
- zipsign 0.3.0 as a command in CI, the version of the `zipsign-api` of the table; PowerShell
  for every script.

## File Structure Plan

New files, and the files that change:

```text
src/main.rs                    changed: the dispatch; the server is `serve_on_stdio`
src/lib.rs                     changed: `pub mod setup`, `help_text`
src/config.rs                  changed: `LLM_BASE_URL`
src/deepening/llm.rs           changed: the API base of the setting, the optional key
src/setup/mod.rs               the module root and its docs
src/setup/dirs.rs              the folders of the user and of the agents
src/setup/fsx.rs               atomic write, backup, files for the owner only
src/setup/settings.rs          the settings file
src/setup/model_check.rs       the one small call to the model
src/setup/plan.rs              the plan and its changes, the diff
src/setup/plan_check.rs        the checks before a write
src/setup/plan_apply.rs        apply, journal, rollback
src/setup/record.rs            the record and its journal API
src/setup/record_types.rs      the validated value types
src/setup/record_store.rs      location, load, atomic save
src/setup/record_check.rs      the result of a check
src/setup/record_drift.rs      the comparison with the files on disk, recovery
src/setup/user_path.rs         the folder of the binary on PATH
src/setup/running.rs           is the program still running
src/setup/download_line.rs     one progress line on stderr
src/setup/check.rs             the step over MCP
src/setup/check_session.rs     the session with the server
src/setup/check_registration.rs the registration read back
src/setup/check_agent.rs       the check of one agent
src/setup/check_text.rs        the line per agent
src/setup/verify.rs            the check of every agent, the rollback
src/setup/release.rs           lookup, download, verification, replace
src/setup/release_latest.rs    the newest release
src/setup/release_sums.rs      SHA256SUMS and its signature
src/setup/release_target.rs    the platform of the computer
src/setup/release_error.rs     the refusals
src/setup/release_keys.rs      the built-in public key
src/setup/release_local.rs     `--release-dir` on 127.0.0.1
src/setup/update_check.rs      the cache of the notice
src/setup/edit/mod.rs, json.rs, toml.rs, toml_keys.rs, toml_json.rs
src/setup/agents/mod.rs, env.rs, problem.rs
src/setup/agents/claude_code.rs, claude_desktop.rs, codex.rs, opencode.rs, antigravity.rs
src/setup/ui/mod.rs            the entry of `setup`: arguments, terminal, exit codes
src/setup/ui/flow.rs           the controller
src/setup/ui/flow_home.rs, flow_settings.rs, flow_select.rs, flow_review.rs
src/setup/ui/flow_apply.rs, flow_install.rs, flow_update.rs, flow_remove.rs
src/setup/ui/app.rs, app_draw.rs, app_term.rs       the full-screen menu
src/setup/ui/fallback.rs, fallback_default.rs       the numbered prompts, no terminal
src/setup/ui/update.rs         the `update` command
src/setup/ui/text.rs, text_update.rs, text_remove.rs, text_changes.rs
deploy/bootstrap/install.ps1.tmpl, install.sh.tmpl
scripts/render-bootstraps.ps1, sign-release-assets.ps1, publish-release.ps1, e2e-run.ps1
RELEASE_SIGNING.md                  the guide to the release signing, at the root
.github/workflows/release.yml          changed
.github/workflows/installer-e2e.yml    new
tests/cli.rs, tests/setup_*.rs
```

Test doubles live in `src/setup/agents/doubles.rs` (the scripted runner, the clock, the
probe, a temporary home) and `src/setup/release_fixtures.rs` (signed archives and a fake
GitHub on `httpmock`).

## Components

### 1. The entry

`src/main.rs` dispatches on the first argument:

| Argument | What happens | Exit code |
|---|---|---|
| none | the binary serves on stdio, as before (criterion 12.1) | as before |
| `--version`, `-V` | `ragflow-claude-mcp <version>` on stdout | 0 |
| `--help`, `-h` | the commands on stdout | 0 |
| `setup` | the installer; the arguments after it go to `SetupArgs::parse` | 0, 1, 2 |
| `update` | the updater; the arguments after it go to `UpdateArgs::parse` | 0, 1, 2 |
| anything else | one line on stderr, the server is not started (criterion 12.3) | 2 |

- The arguments of `setup` and `update` are internal and hidden from `--help`:
  `--bootstrap <tag>`, `--release-dir <dir>`, `--restarted <tag>`, `--updated-from <tag>`.
  They are parsed in pairs, as mmhmem's `SetupArgs::parse`; anything else prints
  `BAD_ARGUMENT` and exits with 2 (criterion 5.8). `update` refuses `--bootstrap`.
- The log subscriber is built only on the path of the server (criterion 12.4). The screens
  go to the terminal; the progress line goes to stderr.
- The module map of `rust-rewrite` gains one line: `main` may use `setup`, and `setup` may
  use `config`, `deepening`, `error`, `validation` and the names of `mcp`. Nothing under
  `mcp`, `deepening`, `ragflow` or `config` uses `setup`.
- Task 2.1 sets the version of the crate to `0.4.0` and opens the entry of 0.4.0 in
  `CHANGELOG.md`.

### 2. The setting `LLM_BASE_URL`

- `src/config.rs`: `ProviderConfig` gains `api_base: Option<String>`, read from the file
  and then from the environment under `LLM_BASE_URL`, like the other settings. An
  environment variable that is set to empty makes it unset, as for every setting. A
  trailing `/` is removed. `deepening` is `Some` when one of seven keys is set (the six of
  0.3.0 and this one).
- The value must start with `http://` or `https://`, else the server fails with the
  message of criterion 2.5, in the style of `RAGFLOW_BASE_URL`.
- `src/deepening/llm.rs`: `endpoint` takes the API base from the setting and falls back to
  `API_BASE_OF`. The key of the provider is required only without the setting; with it and
  without a key the client is built with an empty key, and the request carries
  `Authorization: Bearer` with nothing after the word (settled in task 2.2,
  `research.md`, section 5). The rule of the model name
  (Requirement 7 of the spec `rust-rewrite`) and the headers of OpenRouter stay.
- Without the setting nothing changes: the tests of the rewrite spec stay as they are
  (criterion 12.5).

### 3. The folders of the user

`src/setup/dirs.rs` holds the places, read from the process in one constructor and built
from arguments in tests (criterion 9.5). `UserDirs` also carries the folders of the agents
(`APPDATA`, `XDG_CONFIG_HOME`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `PATH`).

| What | Windows | macOS | Linux |
|---|---|---|---|
| the folder | `%LOCALAPPDATA%\ragflow-mcp` | `~/Library/Application Support/ragflow-mcp` | `$XDG_STATE_HOME/ragflow-mcp`, else `~/.local/state/ragflow-mcp` |
| settings file | `<folder>\config.json` | `<folder>/config.json` | `<folder>/config.json` |
| record | `<folder>\install.json` | `<folder>/install.json` | `<folder>/install.json` |
| backups | `<folder>\backups\<run>\` | `<folder>/backups/<run>/` | `<folder>/backups/<run>/` |
| the cache of the notice | `<folder>\update-check.json` | `<folder>/update-check.json` | `<folder>/update-check.json` |
| the binary | `%LOCALAPPDATA%\Programs\ragflow-mcp\ragflow-claude-mcp.exe` | `~/.local/bin/ragflow-claude-mcp` | `~/.local/bin/ragflow-claude-mcp` |

`<run>` is a UTC timestamp with `:` replaced by `-`.

### 4. The settings file

`src/setup/settings.rs` turns the values the user entered into one `Change`:

- The keys, in this order: `RAGFLOW_BASE_URL`, `RAGFLOW_API_KEY`, the two Cloudflare
  Access values, `PROVIDER`, `DSPY_MODEL`, `LLM_BASE_URL`, and the key of the provider
  (`OPENAI_API_KEY` or `OPENROUTER_API_KEY`). A key without a value is not written
  (criterion 2.2).
- A missing file is created for the owner only. An existing file is edited key by key
  through `edit/json.rs`, so every other key, comment and the order stay (criterion 2.9).
  The file is read as JSONC; a file that does not parse is left alone and named, and the
  install stops before anything else, because the server needs the file.
- The change is `owner_only` and `hide_diff` (criterion 5.4). It is recorded as a file the
  installer created, without a hash: the user may edit the file by hand.
- Permissions (criterion 10.3): on Linux and macOS a mode wider than `0600` is narrowed at
  the next change, with a line in the progress. On Windows the file is written again with
  the access list for the current user when the list grants someone else access.

### 5. The test of the model

`src/setup/model_check.rs` builds the `ProviderConfig` of the entered values and the
`LlmProvider` of the server, and calls `complete_json` once with a small `Prompt` and a
JSON schema (`{"ok": boolean}`), with a deadline of 30 seconds. The call goes through the
client of the server (no proxy, the trust store of the operating system, the repeat of a
call that answers 429 or 5xx), so what passes here passes in a call of query deepening.
The outcome is `Ok`, or a reason through `redact`: an HTTP status with the first 200
characters of the body, a malformed answer, or the deadline (criterion 2.7). No key is in
the reason (criterion 10.2).

### 6. Writing, editing, the plan and the record

Adopted from mmhmem, with the differences named:

| Module | What it does | Difference from mmhmem |
|---|---|---|
| `fsx.rs` | `write_atomic` (a temporary file in the same folder, `sync_all`, `ReplaceFileW` on Windows, which keeps the access list; the mode copied on Unix), `write_owner_only` (`0600`, or `CreateFileW` with an access list for the current user), `backup` (a byte copy, numbered, never overwritten), `create_owner_only` | none |
| `edit/json.rs` | `dialect`, `get`, `set`, `remove`, `remove_and_prune`, `missing_parents` on `jsonc-parser`; comments, whitespace, key order, trailing commas, CRLF and a BOM stay; strict stays strict; the result is parsed again | no arrays, no nested handlers |
| `edit/toml.rs`, `toml_keys.rs`, `toml_json.rs` | `McpServerEntry { command, args: Option<Vec<String>>, env }`: `Some` writes `args`, `None` removes that key, because Codex writes an entry without it (task 1.1); `validate`, `get_table`, `set_table`, `remove_table`, `remove_keys`, `get_item_json` on `toml_edit`; mixed line endings are refused | no fields for `cwd`, `startup_timeout_sec` and `enabled`: those keys of a user stay untouched; no array elements; no marker blocks of an old installer |
| `plan.rs` | `Plan { run, changes }`; `Change { scope, target, action: Add, Update or Remove, before, after, owner_only, hide_diff, missing_parents, summary }`; the kinds of target are `file`, `json_entry { file, pointer, managed_keys }`, `toml_table { file, key, managed_keys }`, `path_entry` and `binary`; `Change::diff` through `similar`, or `HIDDEN_DIFF` | no sections of Markdown, no elements of an array |
| `plan_check.rs` | before a write: the shape; the stale guard (the first change of a file finds its `before` bytes, a later one chains from the `after` before it); the new content parses; a later change does not undo an earlier one; a failure skips the agent (`Stale`, `Invalid`, `Unreadable`) | none |
| `plan_apply.rs` | per change: read again, backup into `backups/<run>/`, journal `applying`, write, journal `done`; per agent: check all, then apply; a failure restores newest first and puts the entries of the record back | none |
| `record.rs`, `record_types.rs`, `record_store.rs`, `record_check.rs`, `record_drift.rs` | `InstallRecord { schema: 1, release, binary { path, sha256 }, path_entry, settings_file, agents }`; `AgentRecord { managed, last_check, pending_user_steps }`; `ManagedEntry { target, sha256, before_sha256, was_managed, backup, missing_parents, created_file, state }`; validated types; atomic save; drift by a normalized hash with `managed_keys`; recovery after an interruption | `settings_file` added; `features`, hooks and `worker_configured` left out |
| `user_path.rs` | `UserPathStore`; `RegistryPath` reads and writes `HKCU\Environment\Path`, keeps `REG_EXPAND_SZ` or `REG_SZ` and every byte, appends only when the folder is missing, broadcasts `WM_SETTINGCHANGE`; on Linux and macOS `path_hint` and `added = false` | none |
| `running.rs` | `used_by_other_process` through the ToolHelp snapshot on Windows, `false` on Unix | none |

- Drift, as in mmhmem. A JSON entry is hashed as the value at its pointer in canonical
  JSON; a TOML table as the JSON view of the item; with `managed_keys` only those keys
  count; a file as its bytes, CRLF read as LF; the binary raw. An edit elsewhere in a
  shared file is `Unchanged` (criterion 6.4). A managed key written `env.RAGFLOW_CONFIG_PATH`
  names one key inside an object of the entry, so another variable beside it in `env` is
  the user's and is not hashed either.
- The record keeps no selection of its own: the flow puts the record of an agent in when
  it is chosen and takes it out when it is removed.
- The record holds no key and no content of the settings file (criterion 6.2). It keeps
  only the path of the file in `settings_file`: after the apply the flow puts the path there
  and takes the managed entry of the settings file out of the record, so a settings file
  that the user edits later is never compared.

### 7. The agents

Each agent is a module with `detect`, `plan`, `check_command`, `plan_remove` and
`pending_steps`, behind the trait `Agent` of `agents/mod.rs`. `DISPLAY_ORDER` is Claude
Code, Claude Desktop, Codex, OpenCode, Antigravity. Every entry runs `<binary>` without
arguments, with `RAGFLOW_CONFIG_PATH` set to the settings file. Task 1.1 confirmed each
format against the installed version of the agent (`research.md`, section 9). Each entry is
written exactly as the agent's own command writes it, so that an entry made that way is
identical to the planned one.

| Agent | Detected by | File | The entry | The command of the check | A step left to the user |
|---|---|---|---|---|---|
| Claude Code | `claude` on `PATH`, `~/.claude`, or `$CLAUDE_CONFIG_DIR` | `~/.claude.json` | `mcpServers.ragflow`: `type: "stdio"`, `command`, `args: []`, `env.RAGFLOW_CONFIG_PATH` | `claude mcp get ragflow`, read for `Status: ✔ Connected` | none |
| Claude Desktop | the profile folder: `%APPDATA%\Claude` and `%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude` on Windows, `~/Library/Application Support/Claude` on macOS, `~/.config/Claude` on Linux | `<profile>/claude_desktop_config.json`, created as `{}\n` when missing | `mcpServers.ragflow`: `command`, `env.RAGFLOW_CONFIG_PATH`; no `args`, as the README shows | none | restart Claude Desktop |
| Codex | `codex` on `PATH`, `$CODEX_HOME` or `~/.codex` | `<CODEX_HOME or ~/.codex>/config.toml` | `[mcp_servers.ragflow]` with `command`, and `[mcp_servers.ragflow.env]` with `RAGFLOW_CONFIG_PATH`; no `args`, as `codex mcp add` writes it | `codex mcp list --json`, read in memory: the server is listed, enabled and has the planned command (it reports no connection) | approve the server in Codex |
| OpenCode | `opencode` on `PATH`, or `$XDG_CONFIG_HOME/opencode`, else `~/.config/opencode` | `opencode.json` or `opencode.jsonc` in that folder: the one that holds the entry, else `.jsonc` when it exists, else `.json`; both holding it is `DuplicateEntry` | `mcp.servers.ragflow`: `type: "local"`, `command: [<binary>]`, `environment.RAGFLOW_CONFIG_PATH` | `opencode mcp list`, polled up to 30 seconds for `✓ ragflow connected` | none |
| Antigravity | `agy` on `PATH`, or `~/.gemini/antigravity-cli`, `antigravity`, `antigravity-ide` | `~/.gemini/config/mcp_config.json`, created as `{}\n` when missing | `mcpServers.ragflow`: `command`, `disabled: false`, `env.RAGFLOW_CONFIG_PATH`; no `args` | `agy mcp list`, read for the row `ragflow  stdio  enabled` | none |

- The keys the installer owns (criterion 4.1) are `command`, `type` and `disabled` where
  the entry has them, `args`, and `RAGFLOW_CONFIG_PATH` of the environment. They are the
  `managed_keys` of the record. `args` is written as `[]` only for Claude Code, whose
  command writes it; an `args` found in another entry is removed, because the server takes
  no argument. Another variable in the environment of the entry is the user's and stays.
- An existing entry that is identical to the planned one is kept and recorded, with no
  change to the file. Any other is an `Update` with its diff and a backup (criterion 4.6).
  This is also how a missing record is rebuilt (criterion 6.6).
- Removal works from the entries of the record. In TOML only the owned keys are removed,
  and the table stays when a key of the user is in it. In JSON the entry `ragflow` is
  removed, with the parents the installer created (`missing_parents`).
- The diff of an entry change (`json_entry`, `toml_table`) shows the entry `ragflow` alone,
  before and after, so that no value of another server in the same file is ever on the
  screen (criterion 10.2), and the difference of an entry changed outside is seen before it
  is overwritten (criterion 6.4). A correction of task 7.2: the whole file with its lines
  of context was shown before.
- The diff of `~/.claude.json` is not shown on the review screen, as in mmhmem: the file holds the history and the other servers of the user, and the summary names the change. Criterion 5.4 names the settings file as its one exception; this is the second, and it was told to the owner.
- Several profiles of Claude Desktop give `AgentProblem::SeveralProfiles` until one is
  chosen. A file that does not parse gives `Unreadable`, `Json` or `Toml`: the agent is
  skipped and named, the other agents go on (criterion 4.2).
- Every edit goes through `jsonc-parser` or `toml_edit` (criterion 4.5). No other runtime
  is started (criterion 4.7).

### 8. The functional check

`verify.rs` runs the check for each chosen and applied agent, in the display order:

1. The registration is read back from the agent's own file (criterion 7.1).
2. The session over MCP (`check_session.rs`): the binary starts as the entry says, with the
   environment of the entry; `initialize`; `tools/list`, which must hold the eight names of
   `TOOL_NAMES`; then `ragflow_list_datasets` with no argument (criterion 7.2).
3. The outcome of the call, by the text of the answer (criterion 7.3): an answer is `pass`;
   `Configuration Error:` is `fail`; `API Error:` is `pending`, with the note `RAGFlow did
   not answer: <reason>`.
4. The command of the agent, where it has one (criterion 7.4). For OpenCode the answer
   is polled until the server shows as connected or 30 seconds pass, because the first
   answer can come before its background service started the servers.
5. The result of the agent, `pass`, `pending` or `fail`, with its details: one line per
   agent (criterion 7.5), with the steps left to the user (criterion 7.6).

A step over MCP has 20 seconds, a command of an agent 30 (criterion 7.8). A `fail` of an
agent whose files changed in this run calls `rollback_agent`: every file is restored newest
first, the entries of the record are put back, and the line says `your settings were
restored` (criterion 4.4). The exit code is 0 when every agent passed or is pending, else 1
(criterion 5.9). Check again runs `verify.rs` alone (criterion 7.7).

### 9. The menu

One controller, `ui/flow.rs`, and three front ends: the full-screen menu (`app*.rs`), the
numbered prompts (`fallback.rs`) and the run without a terminal (`fallback_default.rs`).
The mode is chosen as in mmhmem: no terminal on stdin or on stdout gives `NoTerminal`;
`TERM=dumb` gives `Fallback`; a raw mode that cannot be entered falls back to the prompts
(criterion 5.6).

`Flow::load` writes nothing: it loads the record, resolves an interrupted change in memory,
computes the notes of drift, hashes the binary (criterion 3.7) and detects every agent.

| Screen | What it shows | Keys | Where it goes |
|---|---|---|---|
| Home | `ragflow-claude-mcp <version> is set up` or `is not set up yet`; the installed and the newest version; the RAGFlow address; the model; one row per agent with its state and its last check; the notes of drift | up, down, Enter, `q` | Install, Change, Update to `<version>`, Check again, Remove: only those that apply (criterion 5.2) |
| Settings | the RAGFlow address, the RAGFlow key (hidden), the Cloudflare Access values (optional), the kind of the model, its name, its API base for an endpoint of the user's own, its key (hidden); the test of the model and its result | text, Enter, Esc | Agents (criterion 2.6, criterion 2.8) |
| Agents | one checkbox per agent, every detected agent ticked; an agent that was not detected, with the reason | up, down, space, Enter, Esc | Review (criterion 5.3) |
| Review | every change by file with `+`, `~` or `-` and one line; the entry of `PATH`; the settings file as one line without content | up, down, `d` for a diff, Enter to confirm, Esc | Apply, or back: nothing was changed (criterion 5.4) |
| Progress | one line per agent, the steps left to the user, how to add the folder to `PATH` | Enter | the exit code |

A first install goes Home, Settings, Agents, Review. Change goes the same way with the
recorded selection. `q` or Esc on the review screen is a cancel: exit code 2, nothing
written (criterion 5.5). The keys are listed on every screen (criterion 5.1).

Without a terminal (`fallback_default.rs`), only `setup --bootstrap <tag>` acts, and only
when `RAGFLOW_BASE_URL` and `RAGFLOW_API_KEY` are in its environment: it writes the
settings that are set there, installs every detected agent, checks and prints the progress
(criterion 5.7). Every other sentence of the menu is plain words (criterion 5.10).

### 10. Release assets, signing and trust

The assets of a stable release:

| Asset | Made by | Signed |
|---|---|---|
| `ragflow-claude-mcp-<version>-<target>.zip` or `.tar.gz` | the build jobs of `release.yml`, as today, with the binary and `LICENSE` | in place, the context is the file name |
| `install.ps1`, `install.sh` | `scripts/render-bootstraps.ps1` from `deploy/bootstrap/*.tmpl`, with the tag, the base URL and the SHA-256 of the signed archives | through `SHA256SUMS` |
| `SHA256SUMS` | `scripts/sign-release-assets.ps1`: lower case, two spaces, the file name, sorted by file name, LF, no BOM; it covers every asset but itself and the signature | the signature is separate |
| `SHA256SUMS.sig` | `zipsign sign separate --context SHA256SUMS` | it |

The four targets are `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`,
`aarch64-apple-darwin` and `x86_64-apple-darwin`; the Intel macOS job, on demand, signs
and re-makes the sums the same way (criterion 1.2, criterion 3.2).

`scripts/publish-release.ps1` runs in the `release` environment of the repository, in this
order:

1. Read `RAGFLOW_MCP_RELEASE_SIGNING_KEY`, derive the public key, and refuse a key that is
   not in `src/setup/release_keys.rs` (criterion 3.3). Without the secret it fails.
2. Refuse a binary that carries the marker of the throwaway key (criterion 11.5).
3. Require a green run of the end-to-end job on the commit (criterion 11.6).
4. Sign each archive in place: `zipsign sign <zip or tar> --context <file name> --force`.
5. Render the two scripts with the hashes of the signed archives.
6. Write `SHA256SUMS`, then `SHA256SUMS.sig`.
7. Verify each signature back.
8. Create or update the release with the notes of the entry of that version in
   `CHANGELOG.md`.

`RELEASE_SIGNING.md` has the steps of the owner: `zipsign gen-key release.key
release.pub`; the base64 of the 64-byte key file as the secret of the `release`
environment; the public key as `0xNN` bytes in `release_keys.rs`.

Inside the binary (`release.rs`, `release_sums.rs`, `release_latest.rs`) a download is used
only after this chain (criterion 3.4). Each failure ends before the next step, with the old
binary in place (criterion 3.5):

1. The list of trusted keys is not empty, else `NoTrustedKeys` (criterion 3.6).
2. The newest release: the GitHub API, then the redirect of `releases/latest`. The tag must
   be a stable `vX.Y.Z`, else `NotStable` (criterion 3.1, criterion 3.8).
3. The release lists the archive of the platform, `SHA256SUMS` and `SHA256SUMS.sig`, else
   `MissingAsset`. A platform without an archive is `Unsupported` (criterion 3.9).
4. `SHA256SUMS.sig` is a signature of `SHA256SUMS` by a built-in key, the context
   `SHA256SUMS`, else `BadSumsSignature`.
5. `SHA256SUMS` has one line for the archive, else `NoSumsEntry`.
6. The archive carries a signature by a built-in key, the context being its file name, and
   its SHA-256 is the one of the signed list. A gate before the extraction compares both
   again, so a `SHA256SUMS` served differently cannot pass. Else `BadArchiveSignature` or
   `HashMismatch`.
7. The binary is unpacked and replaced at its recorded path, in place when it is the
   running program; the mode is `0755` on Unix. The record gets the release and the new
   hash.

`--release-dir <dir>` serves a folder on `127.0.0.1` with the routes of the GitHub API,
for the tests and the end-to-end job.

### 11. `update`

In a terminal, `ragflow-claude-mcp update` (criterion 8.3) prints `Looking for a newer
release...`, then `ragflow-claude-mcp <installed> is installed. <newest> is available.` and
`Your settings and your agents stay as they are.`, and asks `Update now? [Y/n]`. Enter is
yes; `n` or the end of the input is no: `Nothing was changed.`, exit code 2. Then it
downloads with the progress line, prints `signature and checksum OK.`, replaces itself and
starts the new program as `update --restarted <tag> [--updated-from <tag>]` on the same
terminal, and returns its exit code. The restarted run checks the agents again
(criterion 8.2). Up to date, it prints so and exits with 0 (criterion 8.1). Without a
terminal it changes nothing and prints the command (criterion 8.4). A rerun of the install
command on a computer with an older release asks the same question once.

### 12. Removal

The action Remove builds its plan from the record only (criterion 8.5), shows it in the
review and asks (criterion 8.8). The settings file stays unless the answer to `Delete your
settings file too? It holds your RAGFlow address and keys. [y/N]` is yes (criterion 8.6).
On Windows, when `used_by_other_process` is true, the line names the agent that has the
server open, and the program is deleted when it has exited, through `self-replace`
(criterion 8.7).

### 13. The update notice

`update_check.rs` keeps `<folder>/update-check.json`, `{"checked_at": <unix seconds>,
"newest_tag": "<tag>"}` or `null`, written atomically. At the start of the server, when a
record exists and `RAGFLOW_NO_UPDATE_CHECK` is not set, a thread named
`ragflow-update-check` looks the newest release up with 10 seconds when the cache is
missing, in the future, or older than 24 hours. A failed lookup keeps the old tag and
records the attempt. `notice` compares the stable tag with `CARGO_PKG_VERSION`, and the
server logs the line on stderr (criterion 8.9).

### 14. The end-to-end job

`.github/workflows/installer-e2e.yml` runs on a push to `main` and on a dispatch with a
tag. On the three runners, `scripts/e2e-run.ps1` builds with the feature
`e2e-release-key` and a throwaway key (`RAGFLOW_E2E_RELEASE_PUBLIC_KEY` at compile time),
packages and signs the assets of the commit, renders the two scripts against a server on
loopback, writes unrelated entries into every agent configuration of a clean user folder,
and runs the scenarios of criterion 11.3 and criterion 11.4 with the real binary
(criterion 11.1, criterion 11.2). The binary carries the marker
`ragflow-mcp-e2e-release-key-build` (criterion 11.5).

## Error handling

Every refusal says what happened and ends with `Nothing was changed.`; nothing is written
before the sentence is complete. The texts of the release chain:

| Situation | Text |
|---|---|
| no archive for the computer | There is no ragflow-claude-mcp release for this computer ({os}, {arch}). Nothing was changed. |
| no key built in | This ragflow-claude-mcp program has no release signing key built in, so it cannot check a download. Nothing was downloaded. |
| a pre-release | The newest release ({tag}) is not a stable release, so it is not installed. Nothing was changed. |
| the lookup failed | Could not look up the ragflow-claude-mcp release: {reason}. Nothing was changed. |
| an asset is missing | The release has no file named {name}, so it cannot be checked. Nothing was changed. |
| a download failed | Could not download {name}: {reason}. Nothing was changed. |
| the signature of the sums | SHA256SUMS.sig is not a valid signature of SHA256SUMS by the ragflow-claude-mcp release key, so the checksum list cannot be trusted. Nothing was changed. |
| no line for the archive | SHA256SUMS has no usable checksum for {name}. Nothing was changed. |
| the hash differs | The download {name} does not match SHA256SUMS: expected SHA-256 {expected}, got {actual}. Nothing was changed. |
| the archive is not signed | The download {name} is not signed by the ragflow-claude-mcp release key ({reason}). Nothing was changed. |
| the replace failed | Could not install the checked program: {reason}. Nothing was changed. |
| no terminal | ragflow-claude-mcp setup asks before it changes anything, and there is no terminal window here to ask in, so nothing was changed. To install, update or remove it, open a terminal window and run: ragflow-claude-mcp setup |
| a bad argument | ragflow-claude-mcp setup does not take any options. Just run: ragflow-claude-mcp setup |

`reason` names the kind and an HTTP status only, never a body. A reason that comes from a
model or from RAGFlow goes through `redact` (criterion 10.2).

## Testing strategy

| Layer | How |
|---|---|
| the entry | `tests/cli.rs` starts the binary with each argument and checks stdout, stderr and the code; the seven tests of `tests/binary.rs` pass with their assertions unchanged (criterion 12.1) |
| `LLM_BASE_URL` | the fake provider of `tests/fake_provider.rs` on localhost, with and without a key (criterion 2.3, criterion 2.4) |
| writing and editing | unit tests on a temporary folder: a round trip gives the original bytes; a BOM, comments, CRLF; an invalid file gives an error and the input stays |
| the plan and the record | a stale file, an invalid content, a failure in the middle, an interrupted change, drift |
| the agents | a temporary home and the scripted runner of `doubles.rs`; the captured output of the command of each agent |
| the check | the real binary against the fake RAGFlow of `tests/common`: the three outcomes, a hang, a missing tool |
| the flows | in process, through a console in memory, on a temporary home: install, a second install, a change, a cancel, a removal |
| the screens | rendered on the test backend of ratatui at 80×24 and at 120×40; the rows and the legend asserted |
| the release chain | throwaway keys and `httpmock`: each refusal of the table, and the old binary still in place |
| like a user | the end-to-end job on the three systems |

No test needs the network, except the end-to-end job, which uses loopback only. No test
changes the environment of its process (criterion 9.5). Every test runs in the matrix of
`tests.yml`, so the permission of the settings file is read back on each system
(criterion 10.1).

## Migration

- No data migrates: a binary 0.3.0 has no record. An entry `ragflow` that a user added by
  hand is handled by criterion 4.6.
- The archives of 0.3.0 are unsigned. The first signed release is 0.4.0, and `update`
  downloads signed releases only.
- The README changes in task 9.3: the one-line install first, the install by hand after
  it. Until then the manual sections stay correct, so no commit leaves the README wrong.
- `rust-rewrite/design.md` gets the line in its table of allowed dependencies, in task
  1.2.

## Requirements traceability

| Requirement | Criteria | Components | Tasks |
|---|---|---|---|
| 1 One obvious way to install | criterion 1.1, criterion 1.2, criterion 1.3, criterion 1.4, criterion 1.5, criterion 1.6 | 10; the scripts of the bootstrap | 6.1, 6.2, 9.3, 9.4 |
| 2 Settings and the work model | criterion 2.1, criterion 2.2, criterion 2.3, criterion 2.4, criterion 2.5, criterion 2.6, criterion 2.7, criterion 2.8, criterion 2.9 | 2, 3, 4, 5, 9 | 2.2, 3.1, 3.2, 7.2 |
| 3 Published, signed releases only | criterion 3.1, criterion 3.2, criterion 3.3, criterion 3.4, criterion 3.5, criterion 3.6, criterion 3.7, criterion 3.8, criterion 3.9 | 9, 10, 11 | 1.3, 1.4, 6.1, 6.3, 6.4, 7.2, 8.1 |
| 4 Agent configuration files are never broken | criterion 4.1, criterion 4.2, criterion 4.3, criterion 4.4, criterion 4.5, criterion 4.6, criterion 4.7 | 6, 7, 8 | 2.3, 2.4, 2.5, 2.6, 4.1, 4.2, 4.3, 4.4, 4.5, 5.2, 9.1 |
| 5 A real menu | criterion 5.1, criterion 5.2, criterion 5.3, criterion 5.4, criterion 5.5, criterion 5.6, criterion 5.7, criterion 5.8, criterion 5.9, criterion 5.10 | 1, 8, 9 | 7.1, 7.2, 7.3, 7.4 |
| 6 A real install record | criterion 6.1, criterion 6.2, criterion 6.3, criterion 6.4, criterion 6.5, criterion 6.6 | 6, 7 | 2.7, 7.2 |
| 7 The installer proves each agent works | criterion 7.1, criterion 7.2, criterion 7.3, criterion 7.4, criterion 7.5, criterion 7.6, criterion 7.7, criterion 7.8 | 8 | 1.1, 5.1, 5.2 |
| 8 Safe updates and removal | criterion 8.1, criterion 8.2, criterion 8.3, criterion 8.4, criterion 8.5, criterion 8.6, criterion 8.7, criterion 8.8, criterion 8.9 | 11, 12, 13 | 2.8, 8.1, 8.2, 8.3 |
| 9 One implementation for every platform | criterion 9.1, criterion 9.2, criterion 9.3, criterion 9.4, criterion 9.5 | 1, 3, 6, 7 | 1.2, 2.6, 2.8, 4.1, 9.1 |
| 10 Key protection | criterion 10.1, criterion 10.2, criterion 10.3 | 4, 5, 8 | 2.3, 3.1, 3.2, 7.2 |
| 11 Proven before release | criterion 11.1, criterion 11.2, criterion 11.3, criterion 11.4, criterion 11.5, criterion 11.6 | 10, 14 | 9.1, 9.2 |
| 12 The server stays as it is | criterion 12.1, criterion 12.2, criterion 12.3, criterion 12.4, criterion 12.5, criterion 12.6, criterion 12.7 | 1, 2 | 2.1, 2.2, 9.3 |

## Decisions

Decisions 1 to 5 are the owner's, taken on 2026-12-16. The others come with this spec and
are approved or changed with it.

| # | Decision | Decided | Alternative considered |
|---|---|---|---|
| 1 | A new spec, `agent-setup`, for the subcommands. Decision 5 of `rust-rewrite` stays: the shell scripts are untouched. | 2026-12-16, the owner | A Requirement 14 of `rust-rewrite` |
| 2 | Five agents: Claude Desktop, Claude Code, Codex, OpenCode and Antigravity. | 2026-12-16, the owner | The three of the README; the seven of mmhmem, with ZCode and Vibe |
| 3 | The full-screen menu, with the numbered prompts as the fallback. | 2026-12-16, the owner | Numbered prompts only |
| 4 | The model takes any OpenAI-compatible endpoint through `LLM_BASE_URL`; the key of the provider is optional while it is set. | 2026-12-16, the owner | OpenAI and OpenRouter only; a third name of a provider |
| 5 | Signed releases with zipsign, a new key pair, the public key built into the binary. | 2026-12-16, the owner | Checksums only; the key of mmhmem |
| 6 | The design of `reliable-installers` is adopted: plan, review, apply, check, record. | 2026-12-16, with the spec | A script per agent |
| 7 | Removal is an action of `setup`, not a subcommand. | 2026-12-16, with the spec | A `remove` subcommand |
| 8 | The settings file and the record share one folder per operating system, at the place of the record in mmhmem. | 2026-12-16, with the spec | `~/.ragflow-mcp.json`, as mmhmem keeps its worker settings |
| 9 | Without a terminal the bootstrap installs only with the RAGFlow values in its environment. | 2026-12-16, with the spec | Placeholders in the settings file; no install without a terminal |
| 10 | A call to RAGFlow that ends in an API or a connection error leaves the step pending; a configuration error fails the check. | 2026-12-16, with the spec | Every failure rolls the agent back |
| 11 | The test of the model goes through the provider of the server, with a JSON schema. | 2026-12-16, with the spec | A plain ping |
| 12 | The update notice is a line in the log on stderr, from a lookup once in 24 hours and only with a record; `RAGFLOW_NO_UPDATE_CHECK` turns it off. | 2026-12-16, with the spec | A note in the result of a tool; no notice |
| 13 | The version of the crate becomes 0.4.0 with task 2.1. The tag `v0.3.0` stays on `19cc38b` and is the owner's. | 2026-12-16, with the spec | 0.3.1; 0.3.0 until the last task |
| 14 | `self_update` and `zipsign-api`, with the pins of mmhmem. | 2026-12-16, with the spec | A downloader and a verifier written here |
| 15 | The end-to-end job builds with a throwaway key, through the feature `e2e-release-key`. | 2026-12-16, with the spec | A test against the real release |
| 16 | Each crate has a line in the table of this spec; the table of `rust-rewrite` points here. | 2026-12-16, with the spec | Rows added to the old table |
| 17 | Linux stays `x86_64-unknown-linux-gnu`, as `release.yml` builds it. | 2026-12-16, with the spec | The static `musl` target of mmhmem |
