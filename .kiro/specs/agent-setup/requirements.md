# Requirements Document

## Introduction

This spec gives `ragflow-claude-mcp` what mmhmem has: an installer that registers the
server in the agents it finds on the computer, one settings file that holds the RAGFlow
connection and the model for query deepening, and an `update` command that installs a
signed release over the running one. The server itself, its eight tools and its behavior
over stdio stay as the spec `rust-rewrite` defined them, with one addition: the setting
`LLM_BASE_URL`, which lets query deepening call any OpenAI-compatible endpoint.

Today a user downloads an archive, checks a sum by hand, adds an entry to each agent's
configuration by hand and keeps a `config.json` somewhere. The README names three clients.
The install is error-prone, the entries drift, and nothing tells the user whether an agent
can reach the server.

The model is mmhmem (`../mmhmem`, its spec `reliable-installers`): one `setup` subcommand
of the binary does the menu, the settings file, every change to an agent configuration,
the check that proves each agent works, the update and the removal. Thin scripts in each
release only download, verify and start it.

Terms used below:

- **the server**: the binary `ragflow-claude-mcp` serving on stdio, as before.
- **the installer**: the same binary started as `ragflow-claude-mcp setup`.
- **agent**: a program that can start MCP servers: Claude Desktop, Claude Code, Codex,
  OpenCode and Antigravity.
- **entry**: the registration of the server in an agent's configuration, named `ragflow`.
- **settings file**: the file per user that holds the settings of the server.
- **record**: the install record of the installer.
- **stable release**: a GitHub release tagged `vX.Y.Z`, without a suffix.
- **0.3.0**: the server as the tag `v0.3.0` ships it, the reference for "as before".

## Boundary Context

- **In scope**: the `setup` and `update` subcommands, `--version` and `--help`; the setting
  `LLM_BASE_URL`; the settings file; the five agents; the record; the signed release assets
  and the one-line bootstraps; the end-to-end job in CI; README, CHANGELOG and CONTRIBUTING.
- **Out of scope**: new tools or a change to the results of a tool; the shell scripts at
  the repository root and under `scripts/legacy/` (decision 5 of `rust-rewrite`); a skill
  or a plugin package for the agents; read hooks; package managers; a per-project install;
  Gitea; the agents ZCode and Vibe.
- **Adjacent expectations**: the configuration format of each agent; the main-only workflow
  in `AGENTS.md`; GitHub releases and environments; zipsign as the signing tool, as mmhmem
  uses it.

## Requirements

### Requirement 1: One obvious way to install

**Objective:** As a user, I want one command for my system that installs the server into the
agents I use, so that I do not edit a configuration file by hand.

#### Acceptance Criteria

1. The README and the notes of each release shall show, before any other way to install,
   exactly one command for Windows, `irm
   https://github.com/norandom/ragflow-mcp/releases/latest/download/install.ps1 | iex`, and
   one command for Linux and macOS, `curl -fsSL
   https://github.com/norandom/ragflow-mcp/releases/latest/download/install.sh | sh`, each
   without an option to choose.
2. Every stable release shall publish `install.ps1` and `install.sh` as assets, each
   rendered for that release with its tag and the SHA-256 of its archives inside.
3. A bootstrap shall download the archive of the computer's platform, compare the SHA-256 of
   the download with the one built into it, unpack the binary into a temporary folder, start
   `ragflow-claude-mcp setup --bootstrap <tag>` from there, delete the folder and return
   the exit code of `setup`.
4. A failed download, a hash that does not match, or a platform without an archive in the
   release shall end the bootstrap with one plain sentence and exit code 1, before anything
   on the computer changes.
5. The README shall say in plain words what is left to do in each agent (for example,
   restart Claude Desktop or approve the server in Codex) and where the settings file is.
6. The install by hand (download the archive, check it against `SHA256SUMS`, add the entry)
   shall stay documented after the one-line install, as the way without the installer.

### Requirement 2: Settings and the work model

**Objective:** As a user, I want to enter the RAGFlow address, the RAGFlow key and the model
for query deepening once, and to see that the model answers, so that every agent uses the
same settings and deepening works from the first call.

#### Acceptance Criteria

1. The installer shall keep every setting in one file per user, at a fixed place of the
   operating system (the settings file), and shall name that file in `RAGFLOW_CONFIG_PATH`
   in every entry it writes. The server reads it as it reads `config.json` today.
2. The settings file shall hold `RAGFLOW_BASE_URL`, `RAGFLOW_API_KEY`, `PROVIDER` and
   `DSPY_MODEL`; the two Cloudflare Access values only when both are given; `LLM_BASE_URL`
   only for an endpoint of the user's own; and the key of the chosen provider only when one
   is given. Nothing is written as an empty string.
3. `LLM_BASE_URL` shall be a setting of the server, read from the file and from the
   environment like the other settings: while it is set, every call of query deepening goes
   to that API base, whichever provider `PROVIDER` names, and the key of the provider is
   optional.
4. Without `LLM_BASE_URL` the server shall behave exactly as in 0.3.0.
5. A `LLM_BASE_URL` that does not start with `http://` or `https://` shall fail the server
   with `Configuration Error: LLM_BASE_URL must start with http:// or https://`; one that is
   not a string in the file with `Configuration Error: LLM_BASE_URL in <path> must be a
   string`.
6. The installer shall ask for the RAGFlow address and key, for the Cloudflare Access values
   as optional, and for the model: the kind (OpenAI, OpenRouter, or an endpoint of the
   user's own), the model name, the API base for an endpoint of the user's own, and the key
   when there is one.
7. Before the review screen the installer shall test the model with one small call shaped
   like a call of query deepening (a JSON schema as the response format) and show
   `Model <name>: OK`, or a warning that names the reason. A model that does not answer is
   a warning and does not stop the install.
8. A key is entered without being echoed and is shown only as `set` or `not set`.
9. When the settings file exists, the installer shall change only the keys it asks about and
   keep every other key and value of the file, including keys it does not know.

### Requirement 3: Published, signed releases only

**Objective:** As a user, I want the installer and `update` to install only a release that
the project signed, so that a broken or a tampered download never reaches my computer.

#### Acceptance Criteria

1. The installer and `update` shall install only a stable release on GitHub: the newest one,
   or the one the bootstrap names; never a branch, a checkout or a pre-release.
2. Every stable release shall publish its archives, `install.ps1`, `install.sh`,
   `SHA256SUMS` covering them, and `SHA256SUMS.sig`, a detached signature of `SHA256SUMS`
   made with the release key.
3. The public release key shall be built into the binary. The private key shall exist only
   as a secret of the `release` environment on GitHub.
4. Before a download is used, the binary shall check, in this order: the signature of
   `SHA256SUMS` against the built-in key; that `SHA256SUMS` lists the archive of the
   computer; the signature inside the archive; the SHA-256 of the archive against the signed
   list.
5. A failed check of criterion 4, a missing asset, or a release without `SHA256SUMS.sig`
   shall stop `setup` and `update` with one sentence that says why and exit code 1, before
   the binary is replaced or any other file changes. The installed version keeps working.
6. A binary without a release key built in shall refuse to download, with a sentence that
   says so.
7. The home screen shall show the installed version and the newest stable release, as a
   version, as `checking...` or as `unknown (offline?)`. It shall hash the installed binary
   again and report when it differs from the recorded SHA-256.
8. A pre-release shall not be offered as an update.
9. When the release has no archive for the computer, the installer shall say so and change
   nothing.

### Requirement 4: Agent configuration files are never broken

**Objective:** As a user, I want the installer to leave the configuration files of my agents
valid and my other entries untouched, so that the agents keep working after an install, an
update or a removal.

#### Acceptance Criteria

1. The installer shall change only its own entry, `ragflow`, and in it only the keys it
   owns: `command`, `type` and `disabled` where the agent's entry has them, `args`, and the
   variable `RAGFLOW_CONFIG_PATH` of the environment of the entry. The entry is written as
   the agent's own command writes it, so that an entry made that way is identical to the
   planned one; an `args` that the command does not write is removed, because the server
   takes no argument. Every other server, key, comment, the whitespace and the order of the
   keys stay as they are.
2. The new content of a file shall be parsed again before it replaces the file. A file that
   does not parse (JSON, JSONC or TOML) is left alone and named; its agent is skipped; the
   other agents go on.
3. Every file shall be written atomically (a temporary file in the same folder, then the
   replace), after a backup of the original was kept.
4. When the check of an agent fails after its files changed, the installer shall restore
   every file of that agent from the backups.
5. The edits shall go through established parsers (`jsonc-parser`, `toml_edit`), never
   through a replacement of text.
6. An entry `ragflow` that exists and was not written by the installer shall be shown in the
   review as replaced, with its diff, and backed up. One that is identical to what the
   installer writes is kept and recorded, without a change to the file.
7. The installer shall run no other runtime than itself: no Node, no Python, no uv.

### Requirement 5: A real menu

**Objective:** As a user, I want a menu that shows the state and asks before it changes
anything, so that I can install and undo without reading a manual.

#### Acceptance Criteria

1. `setup` shall show a full-screen menu for the keyboard: arrows move, space toggles, Enter
   chooses, Esc goes back, `q` quits, and the keys are listed on every screen.
2. The home screen shall show the installed version, the newest release, the RAGFlow
   address, the model, and one row per agent with its state and its last check. It shall
   offer only the actions that apply: Install, Change, Update, Check again, Remove.
3. The agents shall be checkboxes. Every detected agent is ticked by default. An agent that
   was not detected is listed with the reason and cannot be chosen.
4. On a first install the settings come before the agents. The review screen lists every
   change by file with `+`, `~` or `-` and one line each. The diff of a file can be shown,
   except of the settings file. Nothing is written before the user confirms.
5. A cancel at any point before the confirm changes nothing and exits with code 2.
6. A terminal that cannot show the menu (`TERM=dumb`, or no raw mode) gets the same screens
   as numbered prompts.
7. Without a terminal, `setup --bootstrap <tag>` shall install every detected agent only
   when `RAGFLOW_BASE_URL` and `RAGFLOW_API_KEY` are set in its environment, and shall write
   them into the settings file, together with the other settings that are set there.
   Otherwise it changes nothing and prints the command to run in a terminal window. Any
   other run without a terminal changes nothing and prints that command.
8. `setup` shall take no option a user needs. Any other argument is refused with one
   sentence and exit code 2.
9. The exit code of `setup` and `update` shall be 0 when everything is done and every chosen
   agent passed its check or has only steps left to the user, 1 for a failure or a refusal,
   and 2 for a bad argument or a cancel.
10. Every text of the menu shall be plain words: a user who never read this spec understands
    each screen.

### Requirement 6: A real install record

**Objective:** As the installer, I need to know exactly what I added and how each file was
before, so that I can report drift, update and remove without guessing.

#### Acceptance Criteria

1. The installer shall keep one record per user, written atomically, in the same folder as
   the settings file: the release, the path and the SHA-256 of the binary, whether the folder
   of the binary was added to `PATH`, the path of the settings file, and for every agent its
   selection and every file and entry with its hash and the path of its backup.
2. The record shall hold no key and no content of the settings file.
3. Each change shall be journaled in the record (`applying`, then `done`). At the next start
   an interrupted change is finished or undone by comparing the file with the recorded
   hashes. A file that matches neither is reported, and the user is asked.
4. At each start the installer shall compare the record with the files on disk. An entry
   that was changed, deleted or made unreadable outside the installer is a note on the home
   screen. Before an entry that was changed outside is overwritten or removed, the
   difference is shown and the user is asked.
5. The record shall hold the last check of every agent: the time, the result and the
   details.
6. When the record is missing or unreadable, the installer shall rebuild what it can from
   the files on disk (criterion 4.6) and treat the rest as a first install. It removes
   nothing it cannot prove it added.

### Requirement 7: The installer proves each agent works

**Objective:** As a user, I want the installer to check that each agent can reach the
server, so that "set up" means the server works, not that a file was written.

#### Acceptance Criteria

1. After the changes, the installer shall read the registration back from each agent's own
   configuration file.
2. For each chosen and applied agent the installer shall start the server as the entry says
   (the binary with the environment of the entry), perform the MCP handshake, list the tools
   and check that the eight tools are there, then call `ragflow_list_datasets`.
3. The call of criterion 2 has three outcomes. An answer passes. A configuration error fails
   the check and restores the files of the agent (criterion 4.4). An API or connection error
   (RAGFlow does not answer) leaves the step pending with a note and keeps the files.
4. Where an agent has a check command of its own, the installer shall run it: `claude mcp get
   ragflow`, `codex mcp list --json`, `opencode mcp list`, `agy mcp list`. Its output is
   read in memory and never shown.
5. The result shall have one line per agent, for example `Claude Code: OK`, `Claude
   Desktop: set up, restart Claude Desktop`, `Codex: set up, RAGFlow did not answer: …`,
   `OpenCode: failed, your settings were restored: <reason>`.
6. A step only the user can do (restart Claude Desktop, approve the server in Codex) is
   reported as still to do, not as a failure.
7. Check again shall run only the checks and change nothing.
8. Every step shall have a timeout. A server that does not answer is a failed step, never a
   hang.

### Requirement 8: Safe updates and removal

**Objective:** As a user, I want an update that keeps my settings and my agents working, and
a removal that takes out only what was added, so that I can always go back.

#### Acceptance Criteria

1. When the newest stable release is the installed one, `update` changes nothing and says
   so.
2. When a newer stable release exists, the home screen offers `Update to <version> (keeps
   your settings)`. The update replaces the binary after the checks of Requirement 3, keeps
   the settings file and the entries of the agents, records the new release and hash, and
   checks the agents again.
3. `ragflow-claude-mcp update` shall print the installed and the newest version, ask once
   (`Update now? [Y/n]`), download with one progress line, verify, replace itself, start the
   new version with `update --restarted <tag>` and return its exit code. `n` or the end of
   the input changes nothing (exit code 2).
4. `update` without a terminal changes nothing and prints the command to run in a terminal
   window (exit code 1).
5. Remove shall take out only what the record says was added: the entry `ragflow` of every
   agent file, a parent key created by the installer only when nothing else is in it, a file
   created by the installer, the binary, and the entry of `PATH`. The backups stay.
6. The settings file stays, unless the user answers yes to `Delete your settings file too?
   It holds your RAGFlow address and keys. [y/N]`.
7. On Windows the program is not deleted while an agent still has it open: the installer
   says which agent has the server running and deletes the program when it has exited.
8. Removal is an action of `setup` and asks before it changes anything.
9. At start the server shall write one line to its log when a newer stable release is known:
   `ragflow-claude-mcp <version> is available (installed: <version>). To update, run in a
   terminal: ragflow-claude-mcp update`. The lookup runs in the background, at most once in
   24 hours, and only when a record exists. `RAGFLOW_NO_UPDATE_CHECK` set to anything but
   empty, `0` or `false` turns it off. A failed lookup changes nothing.

### Requirement 9: One implementation for every platform

**Objective:** As a maintainer, I want the same Rust code to run on Linux, Windows and
macOS, so that a fix on one system is a fix on all.

#### Acceptance Criteria

1. One Rust implementation in the binary shall do the menu, the settings file, the record,
   every change to an agent configuration, the check, the update and the removal. The
   scripts only download, verify and start.
2. The parts every agent shares shall be modules of their own: writing files, editing JSON,
   JSONC and TOML, the plan with its apply and its rollback. Each agent is one module with
   detect, plan, check and remove.
3. A plan is built once, reviewed and applied unchanged.
4. The binary goes to `%LOCALAPPDATA%\Programs\ragflow-mcp\ragflow-claude-mcp.exe` on
   Windows and to `~/.local/bin/ragflow-claude-mcp` on Linux and macOS. On Windows the
   installer adds that folder to `PATH` through `HKCU\Environment\Path` and keeps every other
   byte of the value. On Linux and macOS it never edits a shell file and prints how to add
   the folder.
5. The environment of the process is read in one place for the user folders and in one place
   for the agent folders. Both take their values as arguments, so that tests work on a
   temporary home and never change the environment of the process.

### Requirement 10: Key protection

**Objective:** As a user, I want my keys readable by me alone, so that the installer does not
make them easier to steal than a file I wrote myself.

#### Acceptance Criteria

1. The settings file is created for the owner only, from its first byte: on Windows with an
   access list for the current user, on Linux and macOS with mode `0600`. It stays so after
   every change by the installer.
2. No key is ever printed, logged, written into the record or into a diff. A key appears as
   `set` or `not set`.
3. When the installer finds the settings file readable by others, it restricts the file
   again at its next change and tells the user.

### Requirement 11: Proven before release

**Objective:** As a maintainer, I want CI to install the way a user does before a release
goes out, so that a broken installer never ships.

#### Acceptance Criteria

1. A workflow shall build the release assets from the commit under test with a throwaway
   key and run the install command of criterion 1.1 on Linux, Windows and macOS, with the
   download pointed at the local build.
2. Each run starts from a clean user folder with unrelated entries in every agent
   configuration file.
3. Each run covers an install, the check, a second install that changes nothing, an update
   from an older release, and a removal that leaves the unrelated entries byte for byte as
   they were.
4. Each run covers a cancelled install, a failed download, a checksum that does not match, a
   signature that does not verify and an agent configuration that does not parse. Each ends
   with the expected exit code and changes nothing.
5. A binary built with the throwaway key carries a marker, and the publish script refuses to
   publish such a binary.
6. The release of a tag waits for a green run of this workflow on the commit of the tag. A
   failure blocks the release.

### Requirement 12: The server stays as it is

**Objective:** As a user of the server, I want the work of the installer to leave the
behavior of the server alone, so that my agents and my prompts keep working.

#### Acceptance Criteria

1. Without arguments the binary serves on stdio as in 0.3.0: the seven tests of
   `tests/binary.rs` pass, with their assertions unchanged.
2. `--version` and `-V` print the version and exit with code 0. `--help` and `-h` print the
   commands and exit with code 0.
3. Any other argument prints one line on stderr and exits with code 2, without starting the
   server.
4. The log subscriber is set up only when the server starts. `setup` and `update` write
   nothing on stdout but their screens.
5. Every test of the rewrite spec passes unchanged, except a test extended for
   `LLM_BASE_URL`.
6. The version of the crate is `0.4.0` and `CHANGELOG.md` has an entry for it.
7. No Python is added to the repository. Scripts are PowerShell.
