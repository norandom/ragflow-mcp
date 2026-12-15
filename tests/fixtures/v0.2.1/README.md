# Recorded from v0.2.1

The files here hold what the Python implementation of commit `ed6c753` produces. They
were recorded on 2026-12-14 with Python 3.12 from the code of that commit, before any
change to it, and they are the reference of the Rust tests. The files of
`record_tool_text.py` were recorded again on 2026-12-15 with the same result, and with one
case more for four tools: `captured-shape`, which runs against the answers captured from
the owner's instance (`../ragflow/captured_2026-12-15.json`).

| File | Holds | Recorder |
|---|---|---|
| `not_found_messages.json` | the dataset-not-found message for 25 lists of names | `record_not_found_messages.py` |
| `validation.json` | what the validators of `common/validation.py` return, one call per line | `record_validation_vectors.py` |
| `document_match.json` | what `find_document_by_name` of `client/ragflow.py` answers for a document name and a document listing, one case per line | `record_document_match.py` |
| `deepening_inputs.json` | what `extract_content_summary` and `extract_key_context` of `dspy/deepening.py` answer for a retrieval response, one case per line | `record_deepening_inputs.py` |
| `tools_list.json` | the answer to `tools/list`, with the one change to it that Requirement 8 approves (8.9) | `record_tool_text.py` |
| `ragflow_<tool>.json` (eight files) | for each tool, the text of its calls for the RAGFlow responses that the case names | `record_tool_text.py` |
| `error_<row>.json` (five files) | for each error row of Table 2 of the spec, the calls that end in that row | `record_tool_text.py` |
| `sdk_input_validation.json` | the calls that the SDK of v0.2.1 rejects before the tool runs | `record_tool_text.py` |
| `config/` | the configuration files that the error cases about settings read | |

To record again, from the repository root at commit `ed6c753`:

    uv run --locked python tests/fixtures/v0.2.1/record_not_found_messages.py
    uv run --locked python tests/fixtures/v0.2.1/record_validation_vectors.py
    uv run --locked python tests/fixtures/v0.2.1/record_document_match.py
    uv run --locked python tests/fixtures/v0.2.1/record_deepening_inputs.py
    uv run --locked python tests/fixtures/v0.2.1/record_tool_text.py

`validation.json` gives the answer the Rust server must give. It differs from the output
of v0.2.1 only where Requirement 8 of the rust-rewrite spec approves a change: a query
that the removed characters leave empty fails (8.4). Calls whose result differs for
another reason are left out and have unit tests instead: an ID with leading or trailing
whitespace (8.6), a boolean or `null` where an integer or a number is due (criterion 4.7),
an integer beyond 64 bits, and the file separators U+001C to U+001F, which Python trims as
whitespace and Rust keeps.

`document_match.json` gives one case per line: the name asked for, the listing that v0.2.1
matched, in the shape its `list_documents` returns, and the answer, or the error it raised.
The document listing of the client was replaced by the listing of the case, so the paging
plays no part. The port has to give the same answer; the unit tests of
`src/ragflow/lookup.rs` replay every case. Left out, with unit tests in the port instead:
two matches of equal score whose `update_time` values are arrays. v0.2.1 orders them as
Python orders lists, and the port answers `error`, as criterion 5.10 of the rust-rewrite
spec says; criterion 8.21 lists the difference.

`deepening_inputs.json` was recorded on 2026-12-15. It gives one case per line: the response
of a retrieval, the summary that v0.2.1 gives its analysis, and the context it gives its
refinement. The port has to build the same texts (criteria 7.5 to 7.7 of the rust-rewrite
spec); the unit tests of `src/deepening/prompts.rs` replay every case. Left out, with unit
tests in the port instead: the response shape that RAGFlow documents, with `data` an object
that holds `chunks`, which v0.2.1 cannot read and the port reads (criterion 7.4; criterion
8.1 lists the difference), and a chunk that is not an object or content that is not text,
which make v0.2.1 raise and the port take as no content.

The files of `record_tool_text.py` hold one object per call: `tool` and `arguments` as
sent; `setup` when the call needs a client built from settings or an active session;
`ragflow`, which names a response set of `../ragflow/` and holds the replies that replace
those of the set; `requests`, what v0.2.1 sent (method, path, query string, JSON body);
and `text`, the one content item of the answer, with `is_error` when the SDK flagged the
call as failed. The recorder drives v0.2.1 through an MCP session in its own process, so
the SDK checks the arguments as it does for a client: a missing, wrongly typed or
out-of-range argument is rejected before the tool runs with `Input validation error: ...`,
which is why those calls are in a file of their own. The recorder stops when v0.2.1 sends
a request that the case did not script, when an answer has other than one content item,
or when a text does not start as its row of Table 2 says.

`text` is what v0.2.1 answered. Where the Rust server answers something else, the case
says so in `difference`, with the criterion that approves it, or in `open`, when the spec
does not list the difference yet. Two things in the request logs are v0.2.1's and not the
port's: its HTTP client sends a request a second time when the server closes the
connection without an answer, and a name lookup lists the datasets up to three times
before it reports that a dataset is not found.

The recorder gives each case its `difference` as Requirement 8 lists it, among them the
rules of the owner's menu of 2026-12-14 (criteria 8.15 and 8.18 to 8.20), so recording
again gives these files as they are.
