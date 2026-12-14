"""Record what `find_document_by_name` of v0.2.1 answers for document listings.

Usage, from the repository root while `src/ragflow_claude_mcp` still equals commit ed6c753:

    uv run --locked python tests/fixtures/v0.2.1/record_document_match.py

Writes `document_match.json` next to this file: one case per line, with the name asked
for, the listing that `list_documents` of v0.2.1 hands to the matching, and the answer.
v0.2.1 reads the score, the order of equal scores and the four statuses in ways that are
hard to judge by reading, among them the pairs of `update_time` values its sort compares;
the Rust port has to give the same answer.

Left out, with unit tests in the port instead: two matches of equal score whose
`update_time` values are arrays. v0.2.1 orders them as Python orders lists, and the port
answers `error` (criterion 5.10 of the rust-rewrite spec; the difference is listed as
criterion 8.21).
"""

import asyncio
import json
import logging
import subprocess
import sys
from pathlib import Path

from ragflow_claude_mcp.client.ragflow import RAGFlowMCPServer

ROOT = Path(__file__).resolve().parents[3]
COMMIT = "ed6c753"
DATASET = "ds1-abcdefghij"
BIG = 2 ** 53
T = 1_728_897_061_948


def document(document_id, name, **fields):
    return {"id": document_id, "name": name, **fields}


def listing(docs):
    return {"code": 0, "data": {"docs": docs, "total": len(docs)}}


def ranked(update_times, name="Report"):
    """Documents with the same name shape and the `update_time` values given, in that order."""
    return [document(f"doc{n}", f"{name} {n}", update_time=value) for n, value in enumerate(update_times)]


def with_update(name, value):
    return document(f"doc-{name}", name, update_time=value)


# The cases: a name, what the listing holds, and a note for the reader.
CASES = [
    ("ranks by score", "report", listing([
        document("d1", "Secret-Report.PDF"),
        document("d2", "Annual report"),
        document("d3", "Report 2024 final"),
        document("d4", "rep"),
        document("d5", "Other notes"),
        document("d6", "REPORT"),
    ])),
    ("the fields of a match", "Notes", listing([
        document("doc1", "Notes", size=12, create_time=1_700_000_000_000, update_time=1_700_000_000_001,
                 chunk_count=3),
        document(None, "notes.bak"),
        document("doc3", "my notes.old", size=None, create_time=None, update_time=None),
        document("doc4", "Notes.", size="big", create_time=[1], update_time=[1]),
        document(7, "no notes.", update_time={"a": 1}),
    ])),
    ("a tie by numbers", "report", listing(ranked([100, T + 100_000, T, 100.5, True, 100.0]))),
    ("a tie by texts", "report", listing(ranked(["2024-12-31", "2025-01-02", "abc", "0"]))),
    ("a tie between missing values", "report", listing([
        document("doc0", "Report 0"),
        document("doc1", "Report 1", update_time=""),
        document("doc2", "Report 2"),
    ])),
    ("a tie between nulls", "report", listing(ranked([None, None]))),
    ("a tie by negative numbers", "report", listing(ranked([-5, -1]))),
    ("a tie by integers beyond the exact range of a double", "report", listing(ranked([BIG + 3, BIG + 5]))),
    ("a tie by a boolean and a number", "report", listing(ranked([False, 0]))),
    ("different scores are not compared", "report", listing([with_update("report", 1), with_update("report.pdf", "later")])),
    ("a number next to text", "report", listing(ranked([1, "x"]))),
    ("text next to a number", "report", listing(ranked(["x", 1]))),
    ("zero next to a missing value", "report", listing([
        document("doc0", "Report 0"),
        document("doc1", "Report 1", update_time=0),
    ])),
    ("false next to a missing value", "report", listing([
        document("doc1", "Report 1", update_time=False),
        document("doc0", "Report 0"),
    ])),
    ("a null next to a missing value", "report", listing([
        document("doc0", "Report 0"),
        document("doc1", "Report 1", update_time=None),
    ])),
    ("a null next to zero", "report", listing(ranked([None, 0]))),
    ("equal scores with another score between them", "report", listing([
        with_update("report", 1),
        with_update("report.pdf", 2),
        with_update("REPORT", "later"),
    ])),
    ("equal scores with another score between them, reversed", "report", listing([
        with_update("report", "later"),
        with_update("report.pdf", 2),
        with_update("REPORT", 1),
    ])),
    ("one text after seventy numbers", "report", listing(ranked(list(range(70)) + ["later"]))),
    ("one value that cannot be ordered, alone in its score", "report", listing([
        with_update("report", [1]),
        with_update("report.pdf", 2),
    ])),
    ("an array next to a number", "report", listing(ranked([[1], 2]))),
    ("an object next to text", "report", listing(ranked([{"a": 1}, "x"]))),
    ("two objects", "report", listing(ranked([{"a": 1}, {"b": 1}]))),
    ("the words that look recent", "news", listing([
        document("a", "Latest News"),
        document("b", "renewal 2023 news"),
        document("c", "CURRENT-news.pdf"),
        document("d", "News letter"),
    ])),
    ("an empty document name", "report", listing([document("e", ""), document("r", "report")])),
    ("a name with a sharp s", "straße", listing([document("s", "Straße Report.pdf"), document("ss", "Strasse Report.pdf")])),
    ("a name asked for with a sharp s", "STRASSE report", listing([document("s", "Straße Report.pdf"), document("ss", "Strasse Report.pdf")])),
    ("a document whose name is not text, after a match", "notes", listing([
        document("d1", "Notes"),
        document("d2", 7),
    ])),
    ("a document whose name is null", "notes", listing([document("d2", None)])),
    ("a document whose name is a list, with no match", "zzz", listing([document("d2", ["Notes"])])),
    ("documents that are no objects or have no name", "notes", listing([
        "notes.pdf",
        None,
        {"id": "d1"},
        document("d2", "Notes.pdf"),
    ])),
    ("one match", "notes", listing([document("doc1", "Notes.pdf"), {"name": "Other"}])),
    ("no match", "notes", listing([document("doc1", "Other")])),
    ("no document", "notes", listing([])),
    ("the documents of the demo instance", "REPORT", listing([
        document("doc1", "secret-report.pdf", chunk_count=3, size=7, create_time=T, update_time=T),
        document("doc2", "Q4 2024 summary.docx", chunk_count=0, size=90_211, create_time=1_730_000_000_000,
                 update_time=1_735_689_600_000),
    ])),
    ("the documents of the demo instance, the other name", "summary", listing([
        document("doc1", "secret-report.pdf", chunk_count=3, size=7, create_time=T, update_time=T),
        document("doc2", "Q4 2024 summary.docx", chunk_count=0, size=90_211, create_time=1_730_000_000_000,
                 update_time=1_735_689_600_000),
    ])),
    ("several matches, every tier", "Summary", listing([
        document("d1", "summary-old.docx", update_time=1000),
        document("d2", "Summary.PDF", update_time=5000),
        document("d3", "summary", update_time=10),
        document("d4", "Q4 2024 summary", update_time=9000),
        document("d5", "summary"),
        document("d6", "summ", update_time=7),
        document("d7", "other.pdf", update_time=9999),
    ])),
    ("a listing that reports a code", "notes", {"code": 102, "message": "Dataset not found"}),
    ("a listing whose code is text", "notes", {"code": "0", "data": {"docs": []}}),
    ("a listing without a code", "notes", {"data": {"docs": []}}),
    ("a listing without data", "notes", {"code": 0}),
    ("a listing with a code of 0.0 and no documents", "notes", {"code": 0.0, "data": {}}),
    ("a listing with a code of false", "notes", {"code": False, "data": {"docs": []}}),
    ("a listing whose data is null", "notes", {"code": 0, "data": None}),
    ("a listing whose data is an array", "notes", {"code": 0, "data": []}),
    ("a listing whose data is text", "notes", {"code": 0, "data": "none"}),
    ("a listing whose documents are text", "notes", {"code": 0, "data": {"docs": "none"}}),
    ("a listing whose documents are null", "notes", {"code": 0, "data": {"docs": None}}),
    ("a listing whose documents are an object", "notes", {"code": 0, "data": {"docs": {}}}),
    ("a listing that is an array", "notes", []),
    ("a listing that is text", "notes", "none"),
]


def check_source():
    """Stop unless `src/ragflow_claude_mcp` equals commit ed6c753, which the fixtures come from."""
    same = subprocess.run(
        ["git", "diff", "--quiet", COMMIT, "--", "src/ragflow_claude_mcp"], cwd=ROOT
    ).returncode == 0
    if not same:
        raise SystemExit(f"src/ragflow_claude_mcp differs from commit {COMMIT}; record from that commit")


def server_that_answers(listed):
    """A client of v0.2.1 whose document listing returns `listed`, as `list_documents` built it."""
    server = RAGFlowMCPServer.__new__(RAGFlowMCPServer)

    async def list_documents(dataset_id):
        return listed

    server.list_documents = list_documents
    return server


def answer(name, listed):
    from ragflow_claude_mcp.common.exceptions import RAGFlowAPIError

    try:
        result = asyncio.run(server_that_answers(listed).find_document_by_name(DATASET, name))
    except RAGFlowAPIError as error:
        return {"error": {"class": "RAGFlowAPIError", "message": str(error)}}
    return {"result": result}


def main():
    logging.disable(logging.CRITICAL)
    check_source()
    lines = []
    for note, name, listed in CASES:
        case = {"case": note, "name": name, "listing": listed, **answer(name, listed)}
        lines.append(json.dumps(case, ensure_ascii=True))
    text = "\n".join(lines) + "\n"
    Path(__file__).with_name("document_match.json").write_text(text, encoding="utf-8", newline="\n")
    print(f"{len(lines)} cases recorded")
    for line in lines:
        case = json.loads(line)
        outcome = case.get("error") or case.get("result")
        if isinstance(outcome, dict):
            outcome = {key: value for key, value in outcome.items() if key != "matches"} | {
                "matches": [match.get("name") for match in outcome.get("matches", [])]
            }
        print(f"  {case['case']}: {json.dumps(outcome, ensure_ascii=True)}")


if __name__ == "__main__":
    sys.exit(main())
