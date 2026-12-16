# RAGFlow MCP for Claude Desktop, Codex, and Antigravity

[![GitHub release](https://img.shields.io/github/v/release/norandom/ragflow-claude-desktop-local-mcp?sort=semver)](https://github.com/norandom/ragflow-claude-desktop-local-mcp/releases)
[![Tests](https://github.com/norandom/ragflow-claude-desktop-local-mcp/actions/workflows/tests.yml/badge.svg)](https://github.com/norandom/ragflow-claude-desktop-local-mcp/actions/workflows/tests.yml)

Search documents you already have in [RAGFlow](https://github.com/infiniflow/ragflow) from your AI client. This local MCP server retrieves document chunks and similarity scores, so you can ask questions across your knowledge bases without copying passages into each conversation.

Start with ordinary retrieval. You need a RAGFlow API key, but no separate OpenAI or OpenRouter key for this server unless you enable optional query deepening. Your AI client still needs its own account or model configuration.

I built this for my own R&D. Try it on a dataset whose contents you know before relying on it for research. The first check is concrete: can your client list that dataset and retrieve a passage you can verify in the original document?

## Before you start

You need:

- A reachable RAGFlow instance with an API key and at least one parsed, indexed document.
- One of the systems of the automatic release: Linux x86-64, Windows x86-64 or macOS with Apple silicon. The binary for macOS with Intel is built on request (see Install and configure).
- Claude Desktop, Codex CLI, Antigravity CLI (`agy`), or another client that can launch a local stdio MCP server.

The server is one binary. You do not need Python, uv or a checkout of this repository. Building it from the source is described under Development.

This project connects to an existing RAGFlow installation. It does not install RAGFlow or upload and index your documents.

The MCP process runs on your computer. Queries go to your RAGFlow instance; retrieved content returns to your AI client and may be sent to that client's model provider. Optional query deepening also sends queries and the passages a search found to the provider you configure below. Check those data paths before using sensitive documents.

## Install and configure

Download the archive of the latest [release](https://github.com/norandom/ragflow-claude-desktop-local-mcp/releases) for your system:

| System | Archive |
| --- | --- |
| Linux x86-64 | `ragflow-claude-mcp-<version>-x86_64-unknown-linux-gnu.tar.gz` |
| Windows x86-64 | `ragflow-claude-mcp-<version>-x86_64-pc-windows-msvc.zip` |
| macOS with Apple silicon | `ragflow-claude-mcp-<version>-aarch64-apple-darwin.tar.gz` |
| macOS with Intel | `ragflow-claude-mcp-<version>-x86_64-apple-darwin.tar.gz` |

The archive for macOS with Intel is built on request and added to its release later; when a release does not have it yet, build from the source (see Development). Each archive holds the binary and the `LICENSE` file.

Before you unpack an archive, check it against `SHA256SUMS` of the release. Compute the checksum:

```sh
sha256sum ragflow-claude-mcp-<version>-x86_64-unknown-linux-gnu.tar.gz
```

```sh
shasum -a 256 ragflow-claude-mcp-<version>-aarch64-apple-darwin.tar.gz
```

```powershell
Get-FileHash .\ragflow-claude-mcp-<version>-x86_64-pc-windows-msvc.zip
```

The line must equal the one of that archive in `SHA256SUMS`. Then unpack the archive and put the binary where you want to keep it, for example `~/.local/bin` on Linux or macOS. In the examples below, `/absolute/path/to/ragflow-claude-mcp` stands for that path (`ragflow-claude-mcp.exe` on Windows).

Create `config.json` with these two entries:

```json
{
  "RAGFLOW_BASE_URL": "http://your-ragflow-server:9380",
  "RAGFLOW_API_KEY": "replace-with-your-ragflow-api-key"
}
```

Use the base URL, without `/api/v1`. Use HTTPS when connecting across an untrusted network. The file contains a credential: keep it private. [config.json.sample](config.json.sample) lists the optional settings; leave unused placeholder credentials out of your working configuration. In the examples below, `/absolute/path/to/config.json` stands for this file.

Environment variables override values in the file. `RAGFLOW_CONFIG_PATH` selects the config file; otherwise the server reads `config.json` from its working directory, which depends on the client that starts the server, so set it as the examples do. There is no built-in RAGFlow address or API key.

## Connect your client

Choose one client below. Each entry names the binary and points `RAGFLOW_CONFIG_PATH` at your `config.json`, so the server finds it wherever the client starts it. On Windows, `C:/Users/you/...` paths work in these examples. Quote paths containing spaces.

The client starts the server on demand over stdio. You do not need to start a web server or open a local port.

### Claude Desktop

Open Settings, then Developer, then Edit Config. Add the `ragflow` entry to the existing `mcpServers` object in `claude_desktop_config.json`; preserve your other servers.

```json
{
  "mcpServers": {
    "ragflow": {
      "command": "/absolute/path/to/ragflow-claude-mcp",
      "env": {
        "RAGFLOW_CONFIG_PATH": "/absolute/path/to/config.json"
      }
    }
  }
}
```

Fully quit and reopen Claude Desktop. If it cannot start the server, check that `command` holds the full path of the binary (`ragflow-claude-mcp.exe` on Windows). See the [local MCP setup guide](https://modelcontextprotocol.io/docs/develop/connect-local-servers) for client configuration and logs.

### Codex CLI

Register the local command:

```sh
codex mcp add ragflow --env "RAGFLOW_CONFIG_PATH=/absolute/path/to/config.json" -- /absolute/path/to/ragflow-claude-mcp
codex mcp get ragflow
```

Start a new `codex` session and use `/mcp` to check the connection. Codex stores MCP settings in `~/.codex/config.toml`; alternatively, add this table there instead of running the registration command:

```toml
[mcp_servers.ragflow]
command = "/absolute/path/to/ragflow-claude-mcp"

[mcp_servers.ragflow.env]
RAGFLOW_CONFIG_PATH = "/absolute/path/to/config.json"
```

The `--env` option belongs before the `--`. See [OpenAI's MCP documentation](https://developers.openai.com/codex/mcp) for client settings.

### Antigravity CLI (`agy`)

Register the same stdio command:

```sh
agy mcp add --type stdio --env "RAGFLOW_CONFIG_PATH=/absolute/path/to/config.json" ragflow /absolute/path/to/ragflow-claude-mcp
agy mcp list
```

Start a new `agy` session and open `/mcp` to check the server. If it is disabled, run `agy mcp enable ragflow`.

The options of `agy mcp add` belong before the server name `ragflow`; what follows the name is the command of the server. See [Antigravity's MCP documentation](https://antigravity.google/docs/mcp?tab=cli) for details.

### Other MCP clients

Use the binary as the command and the same `RAGFLOW_CONFIG_PATH` as above. This server exposes stdio, not an HTTP MCP endpoint: do not enter your RAGFlow URL as an MCP server URL.

## Verify your first retrieval

In your client, ask:

```text
Use ragflow_list_datasets and show the available dataset names.
```

Then substitute an actual dataset name and a question whose answer you know:

```text
Use ragflow_retrieval_by_name with dataset_names ["My Knowledge Base"],
query "What does the document say about our backup schedule?",
page_size 5, and deepening_level 0.
Show the returned passages and their document references before summarizing.
```

A working connection returns dataset names, then relevant chunks from the selected dataset. Compare a returned passage with its source. If the passage is missing or irrelevant, check indexing and retrieval settings before enabling deepening. A fluent answer alone does not establish that retrieval worked.

For a team trial, have someone familiar with the dataset check a few known-answer queries. Share the queries and source checks with a colleague who uses the same material before adding more datasets.

## Search options and tools

`ragflow_retrieval_by_name` is the usual starting point. It takes `dataset_names` (a list) and `query`. Use `ragflow_retrieval` with `dataset_ids` when you want to avoid ambiguity in name matching.

| Option | Default | When to change it |
| --- | --- | --- |
| `document_name` | No filter | Restrict retrieval to a document; names match fuzzily. |
| `page_size` | `10` | Request fewer chunks for a quick check or more for broader research. |
| `page` | `1` | Fetch another page. |
| `similarity_threshold` | `0.2` | Lower it to admit more results; raise it to filter weak matches. |
| `top_k` | `1024` | Change the candidate pool used for vector search. |
| `deepening_level` | `0` | Try 1, 2 or 3 after you configure a provider; see Query deepening for what each level costs. |

To search several datasets, pass multiple names, for example `["Finance Reports", "Legal Documents"]`. Use datasets with compatible embedding models. Dataset lookup is case-insensitive and supports partial names; use exact names or IDs when several are similar.

For a document-specific query, first list documents, then use a specific `document_name`. Fuzzy matching can select a different document than you intended; inspect the response metadata for matches.

| Tool | Required inputs | Purpose |
| --- | --- | --- |
| `ragflow_list_datasets` | None | List datasets accessible with your API key. |
| `ragflow_list_documents` | `dataset_id` | List documents in a dataset. |
| `ragflow_list_documents_by_name` | `dataset_name` | List documents using a dataset name. |
| `ragflow_get_chunks` | `dataset_id`, `document_id` | Read chunks for a document. |
| `ragflow_retrieval` | `dataset_ids`, `query` | Retrieve chunks by dataset IDs. |
| `ragflow_retrieval_by_name` | `dataset_names`, `query` | Retrieve chunks by dataset names. |
| `ragflow_list_sessions` | None | Inspect locally tracked chat sessions. |
| `ragflow_reset_session` | `dataset_id` | Reset a tracked session. |

## Optional configuration

### Query deepening

Deepening asks a second model, the provider you configure, to read what a search found and to rewrite the query. It adds latency and provider usage charges. Leave `deepening_level` at `0` for ordinary retrieval.

For OpenAI, add these entries to your `config.json`:

```json
{
  "PROVIDER": "openai",
  "DSPY_MODEL": "openai/gpt-4o-mini",
  "OPENAI_API_KEY": "replace-with-your-openai-api-key"
}
```

For OpenRouter, use:

```json
{
  "PROVIDER": "openrouter",
  "DSPY_MODEL": "openai/gpt-4o-mini",
  "OPENROUTER_API_KEY": "replace-with-your-openrouter-api-key"
}
```

These are additions to the RAGFlow settings, not replacement files. `PROVIDER` is compared with `openai` and `openrouter` ignoring case. The name in `DSPY_MODEL` goes to OpenRouter as written and to OpenAI without a leading `openai/`. `OPENROUTER_SITE_URL` and `OPENROUTER_SITE_NAME` are optional attribution settings. Restart the MCP server after changing configuration.

For any other OpenAI-compatible endpoint, for example a local model, set `LLM_BASE_URL` to its API base, without `/chat/completions`:

```json
{
  "PROVIDER": "openai",
  "DSPY_MODEL": "mistral-small-2603",
  "LLM_BASE_URL": "http://127.0.0.1:11434/v1"
}
```

While `LLM_BASE_URL` is set, every call of query deepening goes to that address, whichever provider `PROVIDER` names, and the key of the provider (`OPENAI_API_KEY` or `OPENROUTER_API_KEY`) is needed only when the endpoint asks for one. The value must start with `http://` or `https://`. Without `LLM_BASE_URL`, `openai` and `openrouter` use their own addresses and need their key.

Each level costs more. Every provider call sends the query and the passages of a search to the provider, and every pass sends a new search to RAGFlow. Your RAGFlow key goes to RAGFlow only. A tool call has a budget of 60 seconds for all of its searches and provider calls.

| `deepening_level` | Provider calls | Searches to RAGFlow | Result |
| --- | --- | --- | --- |
| `0` | 0 | 1 | The standard retrieval. |
| `1` | up to 2 | up to 2 | One pass: one analysis of the first search and one refined search. |
| `2` | up to 4 | up to 3 | Up to two passes; the second runs only when the first analysis still finds something missing. |
| `3` | up to 6 | up to 4 | Up to three passes, then one result combined from every search. |

The loop stops early when an analysis finds nothing missing. Start with `deepening_level` 1 and compare its result with the one of the plain query. `metadata.deepening` of the answer records the level, the queries that were sent (`queries_used`), the number of searches and the refinement log; `merged` is true only when level 3 combined the searches.

When the provider configuration is invalid, the server logs the cause and answers a standard retrieval: a missing key, an unknown provider, or a key or site setting with a character that cannot go into a request header. A provider call that answers 429 or 5xx is repeated up to three times within the budget. Check the log and the metadata when deepening seems to have no effect.

### Cloudflare Zero Trust

If RAGFlow is behind Cloudflare Access, add both `CF_ACCESS_CLIENT_ID` and `CF_ACCESS_CLIENT_SECRET` from an authorized service token. The server sends the corresponding Access headers with API requests. Leave both unset for a direct RAGFlow connection.

### Reranking

Reranking is left out of this release: the retrieval tools have no `use_rerank` argument and the server reads no `RAGFLOW_DEFAULT_RERANK`. A call that still sends `use_rerank` runs a retrieval without reranking. The rerank model configuration that reranking needs in RAGFlow did not work on the instance this server was built against; reranking comes back when that configuration works.

## Troubleshooting

| Symptom | Check next |
| --- | --- |
| Client cannot start the server | Check that `command` holds the full path of the binary (`ragflow-claude-mcp.exe` on Windows) and that the file exists. After an update, point it at the new binary. |
| Server waits silently in a terminal | It speaks MCP over stdio. Let your client launch it; this is not an interactive shell or HTTP server. |
| Missing configuration | Confirm that `RAGFLOW_CONFIG_PATH` points at your `config.json`, or that the file is in the working directory of the server. Check environment overrides. |
| Connection error or 401 | Check the RAGFlow base URL, network access, and API key. The base URL must include `http://` or `https://`. |
| Cloudflare 403 | Check both Access service-token values and the application's Access policy. |
| Dataset not found | Call `ragflow_list_datasets`, then copy an exact name or use its ID. |
| Empty or irrelevant results | Check that documents are indexed. Try a known phrase and a lower `similarity_threshold`; inspect the selected dataset/document. |
| Deepening has no effect | Check the provider key and `metadata.deepening`. Ordinary retrieval comes back when the provider configuration is invalid. |

For a startup check outside your client, run the binary with the path of your config file. A process that waits for input is the expected result; stop it with Ctrl+C:

```sh
RAGFLOW_CONFIG_PATH=/absolute/path/to/config.json /absolute/path/to/ragflow-claude-mcp
```

```powershell
$env:RAGFLOW_CONFIG_PATH = 'C:/Users/you/config.json'
.\ragflow-claude-mcp.exe
```

Logs go to stderr; `RUST_LOG` sets the level (INFO by default). Review logs before sharing them: queries, document excerpts, and configuration details can be sensitive.

## Changes from v0.2.1

v0.2.1 was the Python implementation. This release is a rewrite in Rust with one binary; the tools and their results stay the same, apart from these changes, each approved by the owner:

- **Query deepening has three distinct levels** (see Query deepening). In v0.2.1, deepening failed before its first provider call on the answer that RAGFlow documents, and its levels differed only in the number of passes.
- **Reranking is left out.** The retrieval tools have no `use_rerank` argument; a call that sends it retrieves without reranking.
- **Errors are clearer.** A RAGFlow answer with a `code` other than 0 is a failed call (`API Error: RAGFlow returned code ...`) and no longer a result. A `total` that is not a number fails a listing with its own message. A missing or wrongly typed argument is rejected before the tool runs, with the message of the rule it breaks; v0.2.1 answered `Input validation error: ...` or a Python type error.
- **Queries and IDs are stricter.** A query that is empty after its search characters are removed is rejected with `Validation Error: Query contains no searchable characters`. A dataset or document ID with leading or trailing whitespace is rejected.
- **Text is UTF-8.** Characters outside ASCII come back as themselves; v0.2.1 wrote them as `\uXXXX` escapes.
- **Configuration errors name the setting.** For example `Configuration Error: RAGFLOW_API_KEY in <path> must be a string`.
- **A provider client that ignores proxy settings.** The RAGFlow client always did; the provider client of v0.2.1 followed them. A user who reaches a provider only through a proxy reaches it in v0.2.1 and not here.
- **A provider call that answers 429 or 5xx is repeated up to three times**, where v0.2.1 repeated it four or seven times.
- **Unknown tools and early requests.** A call to a tool the server does not expose is answered by the MCP layer with an invalid-parameters error; v0.2.1 answered `Validation Error: Unknown tool: ...`. A request that arrives before `initialize` is answered with the same kind of error and the server goes on serving; v0.2.1 exited.

[CHANGELOG.md](CHANGELOG.md) lists the rest.

## Limits and security

The test suite runs against fakes of RAGFlow and of the model provider. It does not certify your RAGFlow version, document relevance, or model-provider setup. See [CHANGELOG.md](CHANGELOG.md) for the maintenance changes and audit findings.

## Update or remove

To update, download the archive of the new release, check it against `SHA256SUMS`, replace the binary and restart your client. Keep your private `config.json`.

To disconnect, remove the `ragflow` entry from Claude Desktop, run `codex mcp remove ragflow`, or run `agy mcp remove ragflow`. Restart the client. Removing the client entry does not delete your RAGFlow data.

## Development

Building from the source needs Git and [Rust](https://rustup.rs/); `rust-toolchain.toml` pins the toolchain. No Python is needed. Run these commands in a checkout, including PowerShell on Windows:

```sh
git clone https://github.com/norandom/ragflow-claude-desktop-local-mcp.git
cd ragflow-claude-desktop-local-mcp
git switch main
git pull --ff-only origin main
rustup toolchain install
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

The binary is then `target/release/ragflow-claude-mcp` (`ragflow-claude-mcp.exe` on Windows). CI runs the same checks on Linux, Windows and macOS. Maintainers work directly on `main` and keep no long-lived feature branches. Use SSH-signed commits as described in [CONTRIBUTING.md](CONTRIBUTING.md) and [COMMIT_SIGNING.md](COMMIT_SIGNING.md).

## License

MIT. See [LICENSE](LICENSE).
