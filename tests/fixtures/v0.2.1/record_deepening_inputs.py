"""Record what the input builders of the deepening of v0.2.1 answer for retrieval responses.

Usage, from the repository root while `src/ragflow_claude_mcp` still equals commit ed6c753:

    uv run --locked python tests/fixtures/v0.2.1/record_deepening_inputs.py

Writes `deepening_inputs.json` next to this file: one case per line, with a retrieval
response and the two texts that `extract_content_summary` and `extract_key_context` of
`dspy/deepening.py` build from it, the summary the analysis gets and the context the
refinement gets. v0.2.1 takes the second content field of a chunk only when the first is
absent, not when it is empty; it shows a chunk under its position among the first five,
even when a chunk before it had no content; and it cuts texts at lengths that are hard to
judge by reading. The Rust port has to build the same texts.

Left out, with unit tests in the port instead: the response shape that RAGFlow documents,
with `data` an object that holds `chunks`, which v0.2.1 cannot read (criterion 7.4 of the
rust-rewrite spec; criterion 8.1 lists the difference); a chunk that is not an object and
content that is text but not a string, which make v0.2.1 raise.
"""

import json
import logging
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
COMMIT = "ed6c753"
LONG = "x" * 300


def chunk(**fields):
    """A chunk as a retrieval lists it, with the fields given."""
    return {"id": "c1", "document_keyword": "notes.pdf", "similarity": 0.75, **fields}


def response(*chunks):
    return {"code": 0, "data": list(chunks)}


# The cases: a note for the reader and the response of a retrieval.
CASES = [
    ("no data", {"code": 0}),
    ("data is null", {"code": 0, "data": None}),
    ("no chunks", {"code": 0, "data": []}),
    ("one chunk with both content fields", response(chunk(content_with_weight="weighted", content="plain"))),
    ("one chunk with content only", response(chunk(content="plain"))),
    ("one chunk with an empty weight and a content", response(chunk(content_with_weight="", content="plain"))),
    ("one chunk with a null weight and a content", response(chunk(content_with_weight=None, content="plain"))),
    ("one chunk without a content field", response(chunk(id="c9"))),
    ("one chunk with an empty content", response(chunk(content=""))),
    ("a weight of zero", response(chunk(content_with_weight=0, content="plain"))),
    ("a weight of false", response(chunk(content_with_weight=False, content="plain"))),
    ("a weight that is an empty list", response(chunk(content_with_weight=[], content="plain"))),
    ("a weight of spaces next to a content", response(chunk(content_with_weight="   ", content="plain"))),
    ("content of 299, 300 and 301 characters", response(
        chunk(id="c1", content_with_weight="a" * 299),
        chunk(id="c2", content_with_weight="b" * 300),
        chunk(id="c3", content_with_weight="c" * 301),
    )),
    ("content of 301 characters with the cut inside a word", response(
        chunk(id="c1", content_with_weight="word " * 60 + "tail"),
        chunk(id="c2", content_with_weight="word " * 59 + "word, and a tail"),
    )),
    ("characters beyond the basic multilingual plane", response(
        chunk(id="c1", content_with_weight="\U0001D11E" * 299),
        chunk(id="c2", content_with_weight="\U0001D11E" * 300),
        chunk(id="c3", content_with_weight="\U0001D11E" * 301),
    )),
    ("characters of two and three bytes", response(
        chunk(id="c1", content_with_weight="\N{EURO SIGN}" * 300),
        chunk(id="c2", content_with_weight="\N{LATIN SMALL LETTER E WITH ACUTE}" * 301),
        chunk(id="c3", content_with_weight="\N{GREEK SMALL LETTER ALPHA}" * 302),
    )),
    ("content with line breaks and tabs", response(
        chunk(content_with_weight="line one\nline two\ttabbed\n"),
    )),
    ("whitespace only", response(chunk(content_with_weight=" \t\n"))),
    ("six chunks", response(*[
        chunk(id=f"c{n}", content_with_weight=f"chunk number {n}") for n in range(1, 7)
    ])),
    ("a chunk without content between two with", response(
        chunk(id="c1", content_with_weight="first"),
        chunk(id="c2"),
        chunk(id="c3", content="third"),
    )),
    ("two chunks without content after one with", response(
        chunk(id="c1", content_with_weight="first"),
        chunk(id="c2", content_with_weight=""),
        chunk(id="c3", content=None),
        chunk(id="c4", content_with_weight="fourth"),
    )),
    ("chunks without content only", response(chunk(id="c1"), chunk(id="c2", content_with_weight=""))),
    ("context of 499 characters", response(
        chunk(id="c1", content_with_weight="a" * 250),
        chunk(id="c2", content_with_weight="b" * 248),
    )),
    ("context of 500 characters", response(
        chunk(id="c1", content_with_weight="a" * 250),
        chunk(id="c2", content_with_weight="b" * 249),
    )),
    ("context of 501 characters", response(
        chunk(id="c1", content_with_weight="a" * 250),
        chunk(id="c2", content_with_weight="b" * 250),
    )),
    ("context of three chunks of 167 characters", response(
        chunk(id="c1", content_with_weight="a" * 167),
        chunk(id="c2", content_with_weight="b" * 167),
        chunk(id="c3", content_with_weight="c" * 167),
    )),
    ("context cut in the third chunk", response(
        chunk(id="c1", content_with_weight="a" * 250),
        chunk(id="c2", content_with_weight="b" * 200),
        chunk(id="c3", content_with_weight="c" * 200),
    )),
    ("context cut right after the space between two chunks", response(
        chunk(id="c1", content_with_weight="a" * 499),
        chunk(id="c2", content_with_weight="b" * 10),
    )),
    ("context cut inside the second chunk", response(
        chunk(id="c1", content_with_weight="\N{LATIN SMALL LETTER E WITH ACUTE}" * 400),
        chunk(id="c2", content_with_weight="\N{LATIN SMALL LETTER O WITH DIAERESIS}" * 200),
    )),
    ("a fourth chunk is not part of the context", response(
        chunk(id="c1", content_with_weight="one"),
        chunk(id="c2", content_with_weight="two"),
        chunk(id="c3", content_with_weight="three"),
        chunk(id="c4", content_with_weight="four"),
    )),
    ("the context skips a chunk without content", response(
        chunk(id="c1", content_with_weight="one"),
        chunk(id="c2"),
        chunk(id="c3", content_with_weight="three"),
        chunk(id="c4", content_with_weight="four"),
    )),
    ("a summary and a context of long chunks", response(
        chunk(id="c1", content_with_weight=LONG + " more of the first", content="unused"),
        chunk(id="c2", content="second " * 60),
        chunk(id="c3", content_with_weight="third"),
        chunk(id="c4", content_with_weight="fourth " * 50),
        chunk(id="c5", content_with_weight="fifth"),
        chunk(id="c6", content_with_weight="sixth"),
    )),
]


def check_source():
    """Stop unless `src/ragflow_claude_mcp` equals commit ed6c753, which the fixtures come from."""
    same = subprocess.run(
        ["git", "diff", "--quiet", COMMIT, "--", "src/ragflow_claude_mcp"], cwd=ROOT
    ).returncode == 0
    if not same:
        raise SystemExit(f"src/ragflow_claude_mcp differs from commit {COMMIT}; record from that commit")


def main():
    logging.disable(logging.CRITICAL)
    check_source()
    from ragflow_claude_mcp.dspy.deepening import DSPyQueryDeepener

    deepener = DSPyQueryDeepener()
    lines = []
    for note, listed in CASES:
        case = {
            "case": note,
            "response": listed,
            "summary": deepener.extract_content_summary(listed),
            "context": deepener.extract_key_context(listed),
        }
        lines.append(json.dumps(case, ensure_ascii=True))
    text = "\n".join(lines) + "\n"
    Path(__file__).with_name("deepening_inputs.json").write_text(text, encoding="utf-8", newline="\n")
    print(f"{len(lines)} cases recorded")
    for line in lines:
        case = json.loads(line)
        shown = [case[key][:60] + ("..." if len(case[key]) > 60 else "") for key in ("summary", "context")]
        print(f"  {case['case']}: {json.dumps(shown, ensure_ascii=True)}")


if __name__ == "__main__":
    sys.exit(main())
