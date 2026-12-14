"""Record the dataset-not-found message of v0.2.1 for lists of names that are hard to print.

Usage, from the repository root at commit ed6c753:

    uv run --locked python tests/fixtures/v0.2.1/record_not_found_messages.py

Writes `not_found_messages.json` next to this file. v0.2.1 builds the message with
an f-string over a Python list, so `str(list)` decides how each name is quoted and
escaped; the Rust port has to print the same text.
"""

import json
import sys
from pathlib import Path

from ragflow_claude_mcp.common.exceptions import DatasetNotFoundError

NAME = "Missing"
NAMES = [
    "Finance",
    "it's",
    'say "hi"',
    "both ' and \" quotes",
    "back\\slash",
    "line\nbreak",
    "tab\there",
    "carriage\rreturn",
    "nul\x00 byte",
    "del\x7f char",
    "c1\x9f control",
    "café",
    "e\u0301 combining",
    "nbsp\u00a0x",
    "zwj\u200djoin",
    "line\u2028sep",
    "private\ue000use",
    "ogham\u1680space",
    "emoji \U0001f600 face",
    "soft\u00adhyphen",
    "",
]
LISTS = [
    ["Finance", "Legal"],
    ["demo kb", "KB 002", "KB 003"],
    ["it's", 'say "hi"', "line\nbreak", "emoji \U0001f600 face"],
    [],
] + [[name] for name in NAMES]


def main() -> None:
    vectors = [
        {"available": names, "text": str(DatasetNotFoundError(NAME, names))} for names in LISTS
    ]
    text = "[\n" + ",\n".join(json.dumps(vector, ensure_ascii=True) for vector in vectors) + "\n]"
    Path(__file__).with_name("not_found_messages.json").write_text(text, encoding="utf-8", newline="\n")
    print(f"{len(vectors)} messages recorded")


if __name__ == "__main__":
    sys.exit(main())
