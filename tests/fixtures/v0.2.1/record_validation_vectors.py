"""Record what the validators of v0.2.1 return, as test vectors for the Rust port.

Usage, from the repository root at commit ed6c753:

    uv run --locked python tests/fixtures/v0.2.1/record_validation_vectors.py

Writes `validation.json` next to this file. Each line is one call: the validator,
the argument, and either the cleaned value or the message of the validation error.
"""

import json
import string
import sys
from pathlib import Path

from ragflow_claude_mcp.common import validation as v0_2_1
from ragflow_claude_mcp.common.exceptions import ValidationError

ALLOWED_IN_ID = frozenset(string.ascii_letters + string.digits + "_-")
QUERY_EMPTY = "Query contains no searchable characters"


def validate_page(page):
    v0_2_1.validate_pagination_params(page=page)
    return page


def validate_page_size(page_size):
    v0_2_1.validate_pagination_params(page_size=page_size)
    return page_size


def record(name, function, argument):
    """One call of one validator, with its result or its error message."""
    try:
        return {"fn": name, "input": argument, "ok": function(argument)}
    except ValidationError as error:
        return {"fn": name, "input": argument, "error": str(error)}


def vectors():
    out = []
    ids = ["", "abc", "a" * 100, "a" * 101, "a-b_C9", "0123456789", "ä", "a.b", "a:b", "a/b",
           "r2flow-01_X", 5, ["abc"]]
    # Every ASCII character that an ID may not hold, inside an otherwise valid ID.
    ids += ["a" + chr(code) + "b" for code in range(128)
            if chr(code) not in ALLOWED_IN_ID and not chr(code).isspace()]
    for dataset_id in ids:
        out.append(record("dataset_id", v0_2_1.validate_dataset_id, dataset_id))
        out.append(record("document_id", v0_2_1.validate_document_id, dataset_id))

    calls = [
        ("dataset_ids", v0_2_1.validate_dataset_ids, [
            ["ds1"], ["ds1", "ds2"], ["ds1", "bad id"], [], "ds1", {"0": "ds1"}, [5], [""], [["x"]],
            ["a" * 100], ["a" * 101],
        ]),
        ("dataset_names", v0_2_1.validate_dataset_names, [
            [" Finance ", "Legal"], ["x" * 201], ["x" * 200], [""], ["Finance", 7], [], "x", [None],
        ]),
        ("dataset_name", v0_2_1.validate_dataset_name, [
            "", "   ", " Finance ", "a" * 200, "a" * 201, " pad " + "a" * 200 + " tail ",
            "æøå Næringsliv", 'with "quotes"', "tab\tname", "line\nbreak",
        ]),
        ("document_name", v0_2_1.validate_document_name, [
            "", " report.pdf ", "b" * 200, "b" * 201, "Q4 2024 summary.docx", 3.5,
        ]),
        ("query", v0_2_1.validate_query, [
            "", " ", "a", "a ", " ab", "ab", "a" * 1000, "a" * 1001, " " + "a" * 1000 + " ",
            "a<b>&c\"d'e'f`g", "what is <b>RAGFlow</b> & 'retrieval'?", "<>", "<> x", "<>x",
            "café — naïve?", "ü", "日本語のクエリ", "😀😀", "\tab\t", "a b",
            "  multiple   spaces  ", "C++ & C# <vs> \"Go\"", "a&b>c", "\u00a0ab\u00a0", "ab\u3000",
            "\u2003ab", 7,
        ]),
        ("page", validate_page, [0, 1, 100, 999, 1000, 1001, -1, 2.0, 2.5, "2", [2], 1e3]),
        ("page_size", validate_page_size, [0, 1, 30, 100, 101, -3, 7.0, "10"]),
        ("similarity_threshold", v0_2_1.validate_similarity_threshold, [
            0, 1, 0.5, 1.0, 1.01, -0.01, 2, -0.0, "0.5", [0.5], 1e-9,
        ]),
        ("top_k", v0_2_1.validate_top_k, [0, 1, 1024, 10000, 10001, -1, 100.0, "5"]),
        ("deepening_level", v0_2_1.validate_deepening_level, [0, 1, 3, 4, -1, 2.0, "2"]),
    ]
    for name, function, arguments in calls:
        out += [record(name, function, argument) for argument in arguments]

    # Approved change 8.4 of the rust-rewrite spec: a query left empty fails instead of
    # being sent.
    for vector in out:
        if vector["fn"] == "query" and vector.get("ok") == "":
            del vector["ok"]
            vector["error"] = QUERY_EMPTY
    return out


def main() -> None:
    table = vectors()
    text = "[\n" + ",\n".join(json.dumps(vector, ensure_ascii=True) for vector in table) + "\n]"
    Path(__file__).with_name("validation.json").write_text(text, encoding="utf-8", newline="\n")
    per_validator = {}
    for vector in table:
        per_validator[vector["fn"]] = per_validator.get(vector["fn"], 0) + 1
    print(f"{len(table)} vectors, {sum('error' in vector for vector in table)} with an error")
    print(json.dumps(per_validator))


if __name__ == "__main__":
    sys.exit(main())
