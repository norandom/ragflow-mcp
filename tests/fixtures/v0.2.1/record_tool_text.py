"""Record the tool list and the tool texts of v0.2.1, as golden fixtures for the Rust port.

Usage, from the repository root, while `src/ragflow_claude_mcp` still equals commit ed6c753:

    uv run --locked python tests/fixtures/v0.2.1/record_tool_text.py

Writes next to this file: `tools_list.json` with the answer to `tools/list` and the one
change to it that the spec approves (criterion 8.9); one file per tool with the text of
its calls; one file per error row of Table 2 of the spec with the calls that end in that
row; and `sdk_input_validation.json` with the calls that the SDK of v0.2.1 rejects before
the tool runs.

A recorded case names the tool, its arguments, what RAGFlow answered (a response set of
`tests/fixtures/ragflow/` with the replies of the case in place of those of the set), the
requests that v0.2.1 sent and the text it returned. Where the Rust server has to answer
something else, the case says so in `difference` with the criterion that approves it, or
in `open` when the spec does not list the difference yet.

The cases named `captured-shape` run against `captured_2026-12-15.json`: the answers of
the owner's instance of 2026-12-15 (task 1.6 of the rust-rewrite spec), with text and
names replaced. They record what v0.2.1 makes of a dataset page without `total`, of
the fields of that instance and of a retrieval page of five.

v0.2.1 runs as a client sees it: an MCP session in this process whose RAGFlow client
talks to a stand-in on localhost. The stand-in replays the responses of the case and
answers nothing that is not scripted. No setting of the machine is read: the settings
leave the environment for the run, and nothing leaves localhost.
"""
import asyncio
import json
import logging
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
RAGFLOW = HERE.parent / "ragflow"

COMMIT = "ed6c753"
KEY = "test-key-0123456789"
DEFAULT_RERANK = "rerank-multilingual-v3.0"
EMPTY_CONFIG = "tests/fixtures/v0.2.1/config/empty.json"
DEEPENING = (
    "Level of query refinement (0-3). 0=none, 1=basic refinement: one refined search. "
    "2=gap analysis: refined searches until the analysis finds nothing missing. "
    "3=full optimization: gap analysis plus one result combined from every search. Default: 0"
)

DOCUMENTED = "documented_v1x.json"
DOCUMENTED_ERRORS = "documented_v1x_errors.json"
RERANK_FAILED = "retrieval_rerank_failed.json"
CAPTURED = "captured_2026-12-15.json"

DATASETS = ("GET", "/api/v1/datasets")
DOCUMENTS = ("GET", "/api/v1/datasets/ds_finance/documents")
CHUNKS = ("GET", "/api/v1/datasets/ds_finance/documents/doc_summary_docx/chunks")
RETRIEVAL = ("POST", "/api/v1/retrieval")

# The dataset and the document that `captured_2026-12-15.json` answers for.
CAPTURED_DATASET = "ds_c01"
CAPTURED_DOCUMENT = "doc_c01"

LIST_DATASETS = "ragflow_list_datasets"
LIST_DOCUMENTS = "ragflow_list_documents"
GET_CHUNKS = "ragflow_get_chunks"
LIST_SESSIONS = "ragflow_list_sessions"
RESET_SESSION = "ragflow_reset_session"
RETRIEVE = "ragflow_retrieval"
RETRIEVE_BY_NAME = "ragflow_retrieval_by_name"
DOCUMENTS_BY_NAME = "ragflow_list_documents_by_name"
TOOLS = (
    LIST_DATASETS,
    LIST_DOCUMENTS,
    GET_CHUNKS,
    LIST_SESSIONS,
    RESET_SESSION,
    RETRIEVE,
    RETRIEVE_BY_NAME,
    DOCUMENTS_BY_NAME,
)

QUERY = "What is the revenue?"

SETTINGS = (
    "RAGFLOW_BASE_URL",
    "RAGFLOW_API_KEY",
    "RAGFLOW_DEFAULT_RERANK",
    "RAGFLOW_CONFIG_PATH",
    "CF_ACCESS_CLIENT_ID",
    "CF_ACCESS_CLIENT_SECRET",
    "PROVIDER",
    "DSPY_MODEL",
    "OPENAI_API_KEY",
    "OPENROUTER_API_KEY",
    "OPENROUTER_SITE_URL",
    "OPENROUTER_SITE_NAME",
)


class Standin:
    """A RAGFlow stand-in on localhost: every route answers from its list of scripted replies."""

    def __init__(self):
        self.lock = threading.Lock()
        self.replies = {}
        self.asked = {}
        self.requests = []
        self.unscripted = []
        self.httpd = HTTPServer(("127.0.0.1", 0), Handler)
        self.httpd.standin = self
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    @property
    def base_url(self):
        return f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def script(self, routes):
        """Serve these routes, each a reply with `method` and `path`, in turn per route."""
        with self.lock:
            self.replies = {}
            for reply in routes:
                self.replies.setdefault((reply["method"], reply["path"]), []).append(reply)
            self.asked = {}
            self.requests = []
            self.unscripted = []

    def answer(self, method, path, query, raw):
        """Take one request and return the reply scripted for its route."""
        with self.lock:
            self.requests.append((method, path, query, raw))
            replies = self.replies.get((method, path))
            if not replies:
                self.unscripted.append(f"{method} {path}")
                return {"status": 500}
            count = self.asked.get((method, path), 0)
            self.asked[(method, path)] = count + 1
            return replies[min(count, len(replies) - 1)]

    def request_log(self):
        """The requests taken since `script`, each with the body parsed as JSON."""
        log = []
        for method, path, query, raw in self.requests:
            entry = {"method": method, "path": path}
            if query:
                entry["query"] = query
            if raw:
                entry["body"] = json.loads(raw)
            log.append(entry)
        return log


class Handler(BaseHTTPRequestHandler):
    """Answers every request from the stand-in that it belongs to."""

    def log_message(self, *args):
        pass

    def answer(self):
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if length else b""
        path, _, query = self.path.partition("?")
        reply = self.server.standin.answer(self.command, path, query, raw)
        if reply.get("close"):
            self.close_connection = True
            return
        text = reply.get("text")
        if text is None:
            text = json.dumps(reply.get("body"))
        payload = text.encode("utf-8")
        self.send_response(reply.get("status", 200))
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    do_GET = answer
    do_POST = answer


def check_source():
    """Stop unless `src/ragflow_claude_mcp` equals commit ed6c753, which the fixtures come from."""
    same = subprocess.run(
        ["git", "diff", "--quiet", COMMIT, "--", "src/ragflow_claude_mcp"], cwd=ROOT
    ).returncode == 0
    if not same:
        raise SystemExit(f"src/ragflow_claude_mcp differs from commit {COMMIT}; record from that commit")


def routes_of(name):
    """The routes of a response set of `tests/fixtures/ragflow/`."""
    return json.loads((RAGFLOW / name).read_text(encoding="utf-8"))["routes"]


def body_of(name, route):
    """The first body that a response set scripts for a route, for a case to build on."""
    for scripted in routes_of(name):
        if (scripted["method"], scripted["path"]) == route:
            return scripted["body"]
    raise SystemExit(f"{name} has no reply for {route[0]} {route[1]}")


def reply(route, body=None, **how):
    """One scripted reply: a body, or a status, a text that is not JSON, or no answer (`close`)."""
    out = {"method": route[0], "path": route[1], "body": body}
    out.update(how)
    return out


def case(name, tool, arguments, responses=DOCUMENTED, overrides=(), setup=None, expect="", **note):
    """One call to record: what is sent, what RAGFlow answers, and the row the text must start with."""
    return {
        "name": name,
        "tool": tool,
        "arguments": arguments,
        "responses": responses,
        "overrides": list(overrides),
        "setup": setup or {},
        "expect": expect,
        **note,
    }


def retrieval(**extra):
    """The arguments of a retrieval of the first dataset."""
    return {"dataset_ids": ["ds_finance"], "query": QUERY, **extra}


def by_name(*names, **extra):
    """The arguments of a retrieval by the given dataset names."""
    return {"dataset_names": list(names), "query": QUERY, **extra}


def configured(env, config_file):
    """The setup of a case whose client is built by `get_ragflow_client()` from these settings."""
    return {"env": env, "config_file": f"tests/fixtures/v0.2.1/config/{config_file}"}


def invalid(name, tool, arguments, **note):
    """A call that ends in the row of Table 2 for an invalid argument."""
    return case(name, tool, arguments, expect="Validation Error: ", **note)


def not_found(name, tool, arguments, **note):
    """A call that ends in the row for a dataset that is not found."""
    return case(name, tool, arguments, expect="Dataset '", **note)


def failed(name, tool, arguments, **note):
    """A call that ends in the row for an API or connection error."""
    return case(name, tool, arguments, expect="API Error: ", **note)


def misconfigured(name, setup, **note):
    """A call that ends in the row for a configuration error."""
    return case(name, LIST_DATASETS, {}, setup=setup, expect="Configuration Error: ", **note)


def broken(name, setup, **note):
    """A call that ends in the row for any other failure."""
    return case(name, LIST_DATASETS, {}, setup=setup, expect="Error: ", **note)


def rejected(name, tool, arguments, **note):
    """A call that the SDK of v0.2.1 rejects before the tool runs."""
    return case(name, tool, arguments, sdk=True, **note)


def ruled(criterion, expected):
    """A difference that Requirement 8 lists, with the criterion that approves it."""
    return {"criterion": criterion, "expected": expected}


def cases():
    """Every case, by the file it is recorded in."""
    ds_finance = {"id": "ds_finance", "name": "Finance 2024"}
    ds_legal = {"id": "ds_legal", "name": "Legal"}
    doc_pdf = {"id": "doc_summary_pdf", "name": "Q4 2024 summary.pdf", "size": 7}
    doc_docx = {"id": "doc_summary_docx", "name": "Q4 2024 summary.docx", "size": 90211}
    one_dataset = [reply(DATASETS, {"code": 0, "data": [ds_finance], "total": 1})]
    chunk_arguments = {"dataset_id": "ds_finance", "document_id": "doc_summary_docx"}

    non_ascii = body_of(DOCUMENTED, RETRIEVAL)
    non_ascii["data"]["chunks"][0]["content"] = "Müller café grew by 12 percent."
    non_ascii["data"]["chunks"][0]["highlight"] = "Müller <em>café</em> grew by 12 percent."
    rerank_failed = body_of(RERANK_FAILED, RETRIEVAL)

    error_body = {
        "criterion": "8.10",
        "expected": "API Error: RAGFlow returned code {code}: {message} (criterion 6.9)",
    }
    # Reranking is left out of this release (criterion 8.24): the port sends none of what
    # v0.2.1 sends for it.
    no_rerank = {
        "criterion": "8.24",
        "request": "the port sends no rerank_id: reranking is left out of this release",
    }
    rerank_error_body = {
        "criterion": "8.24",
        "request": no_rerank["request"],
        "expected": "API Error: RAGFlow returned code {code}: {message}, without a hint (criterion 8.10)",
    }
    wrong_type = {"criterion": "8.7"}

    tools = {
        LIST_DATASETS: [
            case("documented-shape", LIST_DATASETS, {}),
            case("two-pages", LIST_DATASETS, {}, overrides=[
                reply(DATASETS, {"code": 0, "data": [ds_finance], "total": 2}),
                reply(DATASETS, {"code": 0, "data": [ds_legal], "total": 2}),
            ]),
            case("one-page-without-total", LIST_DATASETS, {}, overrides=[
                reply(DATASETS, {"code": 0, "data": [ds_finance, ds_legal]}),
            ]),
            case("page-ends-the-loop-with-a-code", LIST_DATASETS, {}, responses=DOCUMENTED_ERRORS),
            case("page-ends-the-loop-without-a-code", LIST_DATASETS, {}, overrides=[
                reply(DATASETS, {"data": [ds_finance]}),
            ]),
            case("data-is-not-a-list", LIST_DATASETS, {}, overrides=[
                reply(DATASETS, {"code": 0, "data": ds_finance, "total": 1}),
            ]),
            case("entry-without-a-name", LIST_DATASETS, {}, overrides=[
                reply(DATASETS, {"code": 0, "data": [ds_finance, {"id": "ds_orphan"}], "total": 2}),
            ]),
            case("empty-instance", LIST_DATASETS, {}, overrides=[
                reply(DATASETS, {"code": 0, "data": [], "total": 0}),
            ]),
            case("captured-shape", LIST_DATASETS, {}, responses=CAPTURED),
        ],
        LIST_DOCUMENTS: [
            case("documented-shape", LIST_DOCUMENTS, {"dataset_id": "ds_finance"}),
            case("empty-dataset", LIST_DOCUMENTS, {"dataset_id": "ds_legal"}),
            case("total-inside-data", LIST_DOCUMENTS, {"dataset_id": "ds_finance"}, overrides=[
                reply(DOCUMENTS, {"code": 0, "data": {"docs": [doc_pdf], "total": 1}}),
            ]),
            case("total-at-the-top-level", LIST_DOCUMENTS, {"dataset_id": "ds_finance"}, overrides=[
                reply(DOCUMENTS, {"code": 0, "data": {"docs": [doc_pdf]}, "total": 1}),
            ]),
            case("two-pages", LIST_DOCUMENTS, {"dataset_id": "ds_finance"}, overrides=[
                reply(DOCUMENTS, {"code": 0, "data": {"docs": [doc_pdf], "total": 2}}),
                reply(DOCUMENTS, {"code": 0, "data": {"docs": [doc_docx], "total": 2}}),
            ]),
            case("page-ends-the-loop-with-a-code", LIST_DOCUMENTS, {"dataset_id": "ds_finance"}, responses=DOCUMENTED_ERRORS),
            case("docs-is-not-a-list", LIST_DOCUMENTS, {"dataset_id": "ds_finance"}, overrides=[
                reply(DOCUMENTS, {"code": 0, "data": {"docs": "Q4 2024 summary.docx"}}),
            ]),
            case("data-is-not-an-object", LIST_DOCUMENTS, {"dataset_id": "ds_finance"}, overrides=[
                reply(DOCUMENTS, {"code": 0, "data": []}),
            ]),
            case("captured-shape", LIST_DOCUMENTS, {"dataset_id": CAPTURED_DATASET}, responses=CAPTURED),
        ],
        GET_CHUNKS: [
            case("documented-shape", GET_CHUNKS, chunk_arguments),
            case("body-is-not-an-object", GET_CHUNKS, chunk_arguments, overrides=[reply(CHUNKS, [])]),
            case("error-body-returned-as-a-result", GET_CHUNKS, chunk_arguments, responses=DOCUMENTED_ERRORS, difference=error_body),
            case("captured-shape", GET_CHUNKS, {
                "dataset_id": CAPTURED_DATASET, "document_id": CAPTURED_DOCUMENT,
            }, responses=CAPTURED),
        ],
        LIST_SESSIONS: [
            case("no-session", LIST_SESSIONS, {}),
            case("one-session", LIST_SESSIONS, {}, setup={"active_sessions": {"ds_legal": "chat-42"}}),
        ],
        RESET_SESSION: [
            case("no-active-session", RESET_SESSION, {"dataset_id": "ds_finance"}),
            case("active-session", RESET_SESSION, {"dataset_id": "ds_legal"}, setup={"active_sessions": {"ds_legal": "chat-42"}}),
            case("short-id", RESET_SESSION, {"dataset_id": "abc"}, setup={"active_sessions": {"abc": "chat-1"}}),
        ],
        RETRIEVE: [
            case("defaults", RETRIEVE, retrieval()),
            case("explicit-arguments-and-two-datasets", RETRIEVE, {
                "dataset_ids": ["ds_finance", "ds_legal"],
                "query": QUERY,
                "top_k": 30,
                "similarity_threshold": 0.5,
                "page": 2,
                "page_size": 5,
            }),
            case("threshold-zero-sends-the-default", RETRIEVE, retrieval(similarity_threshold=0), difference={
                "criterion": "8.2",
                "request": "the port sends similarity_threshold 0",
            }),
            case("query-cleaned", RETRIEVE, retrieval(query="What is <b>RAGFlow</b> & 'retrieval'?")),
            case("query-left-empty-by-the-cleaning", RETRIEVE, retrieval(query="<>"), difference={
                "criterion": "8.4",
                "expected": "Validation Error: Query contains no searchable characters",
            }),
            case("document-filter-with-one-match", RETRIEVE, retrieval(document_name="Q4 2024 summary.pdf")),
            case("document-filter-with-several-matches", RETRIEVE, retrieval(document_name="summary")),
            case("document-filter-with-equal-matches", RETRIEVE, retrieval(document_name="annual report 2023")),
            case("document-filter-without-a-match", RETRIEVE, retrieval(document_name="missing.pdf")),
            case("document-filter-with-an-empty-name", RETRIEVE, retrieval(document_name="")),
            case("document-filter-with-a-blank-name", RETRIEVE, retrieval(document_name="   ")),
            case("rerank-with-a-model", RETRIEVE, retrieval(use_rerank=True), difference=no_rerank),
            case("rerank-with-a-model-and-a-failed-call", RETRIEVE, retrieval(use_rerank=True), responses=RERANK_FAILED, difference=rerank_error_body),
            case("rerank-without-a-model", RETRIEVE, retrieval(use_rerank=True), setup={"default_rerank": ""}),
            case("rerank-with-page-two", RETRIEVE, retrieval(use_rerank=True, page=2), difference=no_rerank),
            case("rerank-with-a-large-page", RETRIEVE, retrieval(use_rerank=True, page_size=100), difference={
                "criterion": "8.24",
                "request": "the port sends neither rerank_id nor rerank_candidates_count: reranking is left out of this release",
            }),
            case("deepening-without-a-provider", RETRIEVE, retrieval(deepening_level=2)),
            case("non-ascii-text", RETRIEVE, retrieval(), overrides=[reply(RETRIEVAL, non_ascii)], difference={"criterion": "8.5"}),
            case("error-body-returned-as-a-result", RETRIEVE, retrieval(), responses=DOCUMENTED_ERRORS, difference=error_body),
            # The capture asked for a page of five, and its answer is that page.
            case("captured-shape", RETRIEVE, {
                "dataset_ids": [CAPTURED_DATASET], "query": QUERY, "page_size": 5,
            }, responses=CAPTURED),
        ],
        RETRIEVE_BY_NAME: [
            case("one-name", RETRIEVE_BY_NAME, by_name("Finance 2024")),
            case("case-insensitive", RETRIEVE_BY_NAME, by_name("FINANCE 2024")),
            case("two-names", RETRIEVE_BY_NAME, by_name("Finance 2024", "legal")),
            case("fuzzy-match", RETRIEVE_BY_NAME, by_name("Financ")),
            case("name-with-space-around-it", RETRIEVE_BY_NAME, by_name(" Finance 2024 ")),
            case("with-a-document-filter", RETRIEVE_BY_NAME, by_name("Finance 2024", document_name="Q4 2024 summary.pdf")),
            case("rerank-with-a-model-and-a-failed-call", RETRIEVE_BY_NAME, by_name("Finance 2024", use_rerank=True), overrides=[
                reply(RETRIEVAL, rerank_failed),
            ], difference=rerank_error_body),
        ],
        DOCUMENTS_BY_NAME: [
            case("exact-name", DOCUMENTS_BY_NAME, {"dataset_name": "Finance 2024"}),
            case("case-insensitive", DOCUMENTS_BY_NAME, {"dataset_name": "LEGAL"}),
            case("fuzzy-match", DOCUMENTS_BY_NAME, {"dataset_name": "Financ"}),
            case("name-with-space-around-it", DOCUMENTS_BY_NAME, {"dataset_name": " Legal "}),
        ],
    }

    validation = [
        invalid("unknown-tool", "no_such_tool", {}, difference={
            "criterion": "8.8",
            "expected": "the SDK answers that the tool is unknown",
        }),
        invalid("documents-with-an-empty-dataset-id", LIST_DOCUMENTS, {"dataset_id": ""}),
        invalid("documents-with-a-spaced-dataset-id", LIST_DOCUMENTS, {"dataset_id": "bad id"}),
        invalid("documents-with-a-long-dataset-id", LIST_DOCUMENTS, {"dataset_id": "a" * 101}),
        invalid("chunks-with-a-bad-dataset-id", GET_CHUNKS, {"dataset_id": "bad id", "document_id": "also bad"}),
        invalid("chunks-with-an-empty-document-id", GET_CHUNKS, {"dataset_id": "ds_finance", "document_id": ""}),
        invalid("reset-with-a-bad-dataset-id", RESET_SESSION, {"dataset_id": "bad id"}),
        invalid("retrieval-without-dataset-ids", RETRIEVE, {"dataset_ids": [], "query": QUERY}),
        invalid("retrieval-with-a-bad-dataset-id", RETRIEVE, {"dataset_ids": ["bad id"], "query": QUERY}),
        invalid("retrieval-with-an-empty-query", RETRIEVE, retrieval(query="")),
        invalid("retrieval-with-a-short-query", RETRIEVE, retrieval(query="a")),
        invalid("retrieval-with-a-long-query", RETRIEVE, retrieval(query="a" * 1001)),
        invalid("retrieval-checks-the-dataset-ids-first", RETRIEVE, {"dataset_ids": [], "query": "", "page": 0}),
        invalid("retrieval-with-page-zero", RETRIEVE, retrieval(page=0)),
        invalid("retrieval-with-a-page-too-high", RETRIEVE, retrieval(page=1001)),
        invalid("retrieval-with-page-size-zero", RETRIEVE, retrieval(page_size=0)),
        invalid("retrieval-with-a-page-size-too-large", RETRIEVE, retrieval(page_size=101)),
        invalid("retrieval-with-a-threshold-above-one", RETRIEVE, retrieval(similarity_threshold=1.5)),
        invalid("retrieval-with-top-k-zero", RETRIEVE, retrieval(top_k=0)),
        invalid("retrieval-with-a-top-k-too-large", RETRIEVE, retrieval(top_k=10001)),
        invalid("retrieval-by-name-without-dataset-names", RETRIEVE_BY_NAME, {"dataset_names": [], "query": QUERY}),
        invalid("retrieval-by-name-with-an-empty-query", RETRIEVE_BY_NAME, by_name("Finance 2024", query="")),
        invalid("documents-by-name-with-an-empty-name", DOCUMENTS_BY_NAME, {"dataset_name": ""}),
        invalid("documents-by-name-with-a-long-name", DOCUMENTS_BY_NAME, {"dataset_name": "a" * 201}),
    ]

    missing = [
        not_found("retrieval-by-name", RETRIEVE_BY_NAME, by_name("Missing")),
        not_found("retrieval-by-name-with-two-names", RETRIEVE_BY_NAME, by_name("Finance 2024", "Missing")),
        not_found("retrieval-by-name-with-a-quote", RETRIEVE_BY_NAME, by_name("it's")),
        not_found("retrieval-by-name-in-an-empty-instance", RETRIEVE_BY_NAME, by_name("Missing"), overrides=[
            reply(DATASETS, {"code": 0, "data": [], "total": 0}),
        ]),
        not_found("documents-by-name", DOCUMENTS_BY_NAME, {"dataset_name": "Missing"}),
        not_found("documents-by-name-in-an-empty-instance", DOCUMENTS_BY_NAME, {"dataset_name": "Missing"}, overrides=[
            reply(DATASETS, {"code": 0, "data": [], "total": 0}),
        ]),
    ]

    api = []
    for label, tool, arguments, route in (
        ("datasets", LIST_DATASETS, {}, DATASETS),
        ("documents", LIST_DOCUMENTS, {"dataset_id": "ds_finance"}, DOCUMENTS),
        ("chunks", GET_CHUNKS, chunk_arguments, CHUNKS),
        ("retrieval", RETRIEVE, retrieval(), RETRIEVAL),
    ):
        api.extend([
            failed(f"{label}-internal-server-error", tool, arguments, overrides=[reply(route, status=500)]),
            failed(f"{label}-not-found", tool, arguments, overrides=[reply(route, status=404)]),
            failed(f"{label}-invalid-json", tool, arguments, overrides=[reply(route, text="<html>Service Unavailable</html>")]),
            failed(f"{label}-closed-connection", tool, arguments, overrides=[reply(route, close=True)]),
        ])
        if label != "chunks":
            api.append(failed(f"{label}-body-is-not-an-object", tool, arguments, overrides=[reply(route, [])]))
    api.extend([
        failed("datasets-second-page-fails", LIST_DATASETS, {}, overrides=[
            reply(DATASETS, {"code": 0, "data": [ds_finance], "total": 2}),
            reply(DATASETS, status=500),
        ]),
        failed("datasets-total-is-not-a-number", LIST_DATASETS, {}, overrides=[
            reply(DATASETS, {"code": 0, "data": [ds_finance], "total": "two"}),
        ], difference=ruled("8.15", "API Error: Failed to list datasets: total is not a number")),
        failed("documents-second-page-fails", LIST_DOCUMENTS, {"dataset_id": "ds_finance"}, overrides=[
            reply(DOCUMENTS, {"code": 0, "data": {"docs": [doc_pdf], "total": 2}}),
            reply(DOCUMENTS, status=500),
        ]),
        failed("documents-total-is-not-a-number", LIST_DOCUMENTS, {"dataset_id": "ds_finance"}, overrides=[
            reply(DOCUMENTS, {"code": 0, "data": {"docs": [doc_pdf], "total": "two"}}),
        ], difference=ruled("8.15", "API Error: Failed to list documents: total is not a number")),
        failed("retrieval-document-filter-listing-fails", RETRIEVE, retrieval(document_name="Q4 2024 summary.pdf"), overrides=[
            reply(DOCUMENTS, status=500),
        ]),
        failed("retrieval-by-name-listing-fails", RETRIEVE_BY_NAME, by_name("Finance 2024"), overrides=[
            reply(DATASETS, status=500),
        ]),
        failed("documents-by-name-listing-fails", DOCUMENTS_BY_NAME, {"dataset_name": "Finance 2024"}, overrides=[
            reply(DATASETS, status=500),
        ]),
    ])

    configuration = [
        misconfigured("no-settings", configured({}, "missing.json")),
        misconfigured("url-without-a-scheme", configured(
            {"RAGFLOW_BASE_URL": "ragflow.example", "RAGFLOW_API_KEY": KEY}, "empty.json",
        )),
        misconfigured("key-too-short", configured(
            {"RAGFLOW_BASE_URL": "http://127.0.0.1:9/", "RAGFLOW_API_KEY": "short"}, "empty.json",
        )),
        misconfigured("file-is-not-json", configured({}, "broken.json"), difference=ruled(
            "8.18",
            "Configuration Error: Invalid JSON in tests/fixtures/v0.2.1/config/broken.json: {message of the JSON parser of the port}",
        )),
        misconfigured("file-is-not-an-object", configured({}, "list.json"), difference=ruled(
            "8.18", "Configuration Error: config.json must contain a JSON object",
        )),
    ]

    other = [
        broken("url-is-not-text", configured({}, "url_number.json"), difference=ruled(
            "8.18", "Configuration Error: RAGFLOW_BASE_URL in {path} must be a string",
        )),
        broken("key-is-not-text", configured({}, "key_number.json"), difference=ruled(
            "8.18", "Configuration Error: RAGFLOW_API_KEY in {path} must be a string",
        )),
    ]

    sdk = [
        rejected("documents-without-a-dataset-id", LIST_DOCUMENTS, {}, difference=ruled(
            "8.19", "Validation Error: Dataset ID must be a non-empty string",
        )),
        rejected("documents-with-a-dataset-id-that-is-a-number", LIST_DOCUMENTS, {"dataset_id": 5}, difference=wrong_type),
        rejected("chunks-without-a-document-id", GET_CHUNKS, {"dataset_id": "ds_finance"}, difference=ruled(
            "8.19", "Validation Error: Document ID must be a non-empty string",
        )),
        rejected("reset-without-a-dataset-id", RESET_SESSION, {}, difference=ruled(
            "8.19", "Validation Error: Dataset ID must be a non-empty string",
        )),
        rejected("retrieval-without-a-query", RETRIEVE, {"dataset_ids": ["ds_finance"]}, difference=ruled(
            "8.19", "Validation Error: Query must be a non-empty string",
        )),
        rejected("retrieval-with-dataset-ids-that-are-a-string", RETRIEVE, {"dataset_ids": "ds_finance", "query": QUERY}, difference=wrong_type),
        rejected("retrieval-with-a-dataset-id-that-is-a-number", RETRIEVE, {"dataset_ids": [5], "query": QUERY}, difference=wrong_type),
        rejected("retrieval-with-a-query-that-is-a-number", RETRIEVE, {"dataset_ids": ["ds_finance"], "query": 7}, difference=wrong_type),
        rejected("retrieval-with-a-null-document-name", RETRIEVE, retrieval(document_name=None), difference=wrong_type),
        rejected("retrieval-with-a-page-that-is-a-string", RETRIEVE, retrieval(page="2"), difference=wrong_type),
        rejected("retrieval-with-a-threshold-that-is-a-string", RETRIEVE, retrieval(similarity_threshold="0.5"), difference=wrong_type),
        rejected("retrieval-with-a-boolean-threshold", RETRIEVE, retrieval(similarity_threshold=True), difference=wrong_type),
        rejected("retrieval-with-use-rerank-as-a-string", RETRIEVE, retrieval(use_rerank="yes"), difference=wrong_type),
        rejected("retrieval-with-a-deepening-level-that-is-a-string", RETRIEVE, retrieval(deepening_level="2"), difference=wrong_type),
        rejected("retrieval-with-a-deepening-level-above-three", RETRIEVE, retrieval(deepening_level=4), difference=ruled(
            "8.20", "Validation Error: Deepening level must be between 0 and 3 (criterion 4.6)",
        )),
        rejected("retrieval-with-a-deepening-level-below-zero", RETRIEVE, retrieval(deepening_level=-1), difference=ruled(
            "8.20", "a standard retrieval without deepening (criterion 4.6)",
        )),
        rejected("retrieval-by-name-with-dataset-names-that-are-a-string", RETRIEVE_BY_NAME, {
            "dataset_names": "Finance 2024",
            "query": QUERY,
        }, difference=wrong_type),
        rejected("documents-by-name-without-a-dataset-name", DOCUMENTS_BY_NAME, {}, difference=ruled(
            "8.19", "Validation Error: Dataset name must be a non-empty string",
        )),
    ]

    return {
        **tools,
        "error_validation": validation,
        "error_not_found": missing,
        "error_api": api,
        "error_configuration": configuration,
        "error_other": other,
        "sdk_input_validation": sdk,
    }


async def record(session, standin, v0_2_1, case):
    """Run one case and return it with the requests and the text."""
    setup = case["setup"]
    overrides = case["overrides"]
    replaced = {(item["method"], item["path"]) for item in overrides}
    routes = [item for item in routes_of(case["responses"]) if (item["method"], item["path"]) not in replaced]
    standin.script(routes + overrides)

    for name in SETTINGS:
        os.environ.pop(name, None)
    os.environ["RAGFLOW_CONFIG_PATH"] = setup.get("config_file", EMPTY_CONFIG)
    os.environ.update(setup.get("env", {}))

    v0_2_1._ragflow_client = None
    if "env" not in setup and "config_file" not in setup:
        client = v0_2_1.RAGFlowMCPServer(standin.base_url, KEY, setup.get("default_rerank", DEFAULT_RERANK))
        client.active_sessions.update(setup.get("active_sessions", {}))
        v0_2_1._ragflow_client = client

    try:
        result = await session.call_tool(case["tool"], case["arguments"])
    except Exception as error:  # the SDK raised instead of answering
        outcome = {"sdk_error": str(error)}
    else:
        texts = [block.text for block in result.content]
        if len(texts) != 1:
            raise SystemExit(f"{case['name']}: {len(texts)} content items, one is due")
        outcome = {"text": texts[0]}
        if result.isError:
            outcome["is_error"] = True
    finally:
        client = v0_2_1._ragflow_client
        v0_2_1._ragflow_client = None
        if client is not None:
            await client.close_session()

    if standin.unscripted:
        raise SystemExit(f"{case['name']}: no reply scripted for {'; '.join(standin.unscripted)}")
    if case.get("sdk"):
        if not outcome.get("is_error") or not outcome.get("text", "").startswith("Input validation error: "):
            raise SystemExit(f"{case['name']}: the SDK did not reject the call: {outcome}")
    elif "text" in outcome and not outcome["text"].startswith(case["expect"]):
        raise SystemExit(f"{case['name']}: expected {case['expect']!r}, got {outcome['text']!r}")

    recorded = {"name": case["name"], "tool": case["tool"], "arguments": case["arguments"]}
    if setup:
        recorded["setup"] = setup
    ragflow = {"responses": case["responses"]}
    if overrides:
        ragflow["overrides"] = overrides
    recorded["ragflow"] = ragflow
    recorded["requests"] = standin.request_log()
    recorded.update(outcome)
    for key in ("difference", "open"):
        if key in case:
            recorded[key] = case[key]
    return recorded


def tool_list(tools):
    """The recorded tool list with the change that criterion 8.9 approves."""
    names = [tool["name"] for tool in tools]
    if names != list(TOOLS):
        raise SystemExit(f"the tool list is {names}")
    deepening = [tool["name"] for tool in tools if "deepening_level" in tool["inputSchema"]["properties"]]
    if deepening != [RETRIEVE, RETRIEVE_BY_NAME]:
        raise SystemExit(f"deepening_level is described by {deepening}")
    return {
        "tools": tools,
        "approved_changes": [{
            "criterion": "8.9",
            "tools": deepening,
            "property": "inputSchema.properties.deepening_level.description",
            "text": DEEPENING,
        }],
    }


def write(name, data):
    """Write one fixture file with ASCII escapes and LF line ends; return its length."""
    text = json.dumps(data, ensure_ascii=True, indent=2) + "\n"
    (HERE / name).write_text(text, encoding="utf-8", newline="\n")
    return len(text)


async def record_all():
    """Record the tool list and every case; return what was written."""
    for name in SETTINGS:
        os.environ.pop(name, None)

    from mcp.shared.memory import create_connected_server_and_client_session

    import ragflow_claude_mcp.server as v0_2_1

    logging.disable(logging.INFO)
    standin = Standin()
    written = []
    try:
        async with create_connected_server_and_client_session(v0_2_1.server) as session:
            listed = await session.list_tools()
            tools = [tool.model_dump(mode="json", by_alias=True, exclude_none=True) for tool in listed.tools]
            written.append(("tools_list.json", 1, write("tools_list.json", tool_list(tools))))
            for name, pending in cases().items():
                recorded = [await record(session, standin, v0_2_1, case) for case in pending]
                written.append((f"{name}.json", len(recorded), write(f"{name}.json", recorded)))
    finally:
        standin.httpd.shutdown()
        standin.httpd.server_close()
    return written


def main():
    check_source()
    for name, count, size in asyncio.run(record_all()):
        print(f"{name}: {count} case{'s' if count != 1 else ''}, {size} characters")
    return 0


if __name__ == "__main__":
    sys.exit(main())
