"""Make response sets of this directory from a capture of the diagnosis tool of task 1.6.

Usage, from the repository root, with the capture outside the repository:

    uv run --locked python tests/fixtures/ragflow/make_captured_set.py <capture.json> [--check]

Writes `captured_<date>.json` with the answers of the owner's instance to the four routes
that the port uses, and `retrieval_rerank_failed.json` with its answer to a reranked
retrieval that failed. Field names and their order are those of the instance. Nothing of
the text, names or identifiers of the capture is written:

- IDs of datasets, documents, chunks and images, the user and the tenant, thumbnails and
  avatars become neutral values, and what was equal stays equal;
- names of datasets and documents, descriptions, the text of chunks, its tokenized form and
  its highlight become made-up text of the same kind;
- dates, numbers, enumerations, parser configurations and the processing messages of
  RAGFlow are kept as captured. The diagnosis tool cut text longer than 120 characters;
  the marker it added to a cut string is removed here.

A field without a rule stops the script, so a capture of another shape is read before any
of it is written. With `--check` nothing is written, and the script fails when a file
differs from what the capture gives.
"""
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
SHORT = 40
MARKER = re.compile("\u2026\\[\\d+ chars\\]$")
DOCUMENTS = re.compile(r"^/api/v1/datasets/([^/]+)/documents$")
CHUNKS = re.compile(r"^/api/v1/datasets/([^/]+)/documents/([^/]+)/chunks$")
RETRIEVAL_BODY = {"question", "dataset_ids", "top_k", "similarity_threshold", "page", "page_size"}
QUARTERS = ("FIRST", "SECOND", "THIRD", "FOURTH")

DATASET_KEPT = {
    "chunk_count", "chunk_method", "create_date", "create_time", "document_count",
    "embedding_model", "language", "pagerank", "parser_config", "permission",
    "similarity_threshold", "status", "token_num", "update_date", "update_time",
    "vector_similarity_weight",
}
DOCUMENT_KEPT = {
    "chunk_count", "chunk_method", "create_date", "create_time", "meta_fields",
    "parser_config", "process_begin_at", "process_duration", "progress", "run", "size",
    "source_type", "status", "suffix", "token_count", "type", "update_date", "update_time",
}
DOCUMENT_CHUNK_KEPT = {"available", "important_keywords", "positions", "questions"}
RETRIEVAL_CHUNK_KEPT = {
    "doc_type_kwd", "important_keywords", "positions", "similarity", "term_similarity",
    "vector_similarity",
}


def keep(value, field):
    """A value as captured, after a check that it holds no text: short strings inside ASCII."""
    if isinstance(value, str):
        if len(value) > SHORT or not value.isascii():
            raise SystemExit(f"{field} holds {len(value)} characters; give it a rule")
        return value
    if isinstance(value, list):
        return [keep(item, field) for item in value]
    if isinstance(value, dict):
        return {key: keep(item, field) for key, item in value.items()}
    return value


def cut(value):
    """A string as the diagnosis tool cut it, without the marker of the cut."""
    if not isinstance(value, str):
        raise SystemExit(f"a processing message is {type(value).__name__}")
    text = MARKER.sub("", value)
    if "\u2026" in text or not text.isascii():
        raise SystemExit("a processing message holds a character the rules did not expect")
    return text


def passage(number):
    """A made-up text for a chunk."""
    return (
        f"{QUARTERS[(number - 1) % 4]} QUARTER {2019 + (number - 1) // 4} --Captured notes "
        f"{number:02d}. Notes on the quarterly figures: revenue, costs and margins."
    )


def tokens(text):
    """The words of a text in lower case, long ones cut as RAGFlow's tokenized form cuts them."""
    return [word[:6] if len(word) > 7 else word for word in re.findall(r"[a-z0-9]+", text.lower())]


def dataset_name(index, captured):
    """A made-up name of the kind of the captured one."""
    plain = f"Dataset {index:02d}"
    if "_" in captured:
        return plain.lower().replace(" ", "_")
    if captured.isupper():
        return f"XR{index:02d}"
    if any(char.isdigit() for char in captured):
        return f"Archive {2000 + index}"
    return plain


def description(index, captured):
    """A made-up description; none and one of spaces only stay as they are."""
    if captured is None or not captured.strip():
        return captured
    if index % 5 == 0:
        return f"Dataset {index:02d} (draft), for the tests."
    return f"Notes of dataset {index:02d}, for the tests."


def document_name(number):
    """A made-up file name of the kind of the captured ones."""
    return f"{2019 + (number - 1) // 4}_q{(number - 1) % 4 + 1}_captured_notes_{number:02d}.pdf"


class Replacements:
    """The neutral values of one capture, and the strings of the capture they stand for."""

    def __init__(self):
        self.numbers = {"dataset": {}, "document": {}}
        self.chunks = {}
        self.passages = {}
        self.texts = set()

    def hide(self, value):
        """Remember a string of the capture, so that nothing written holds it."""
        if isinstance(value, str) and len(value) >= 4:
            self.texts.add(value)

    def register(self, kind, captured):
        """The made-up ID of a dataset or a document met in its listing, which numbers it."""
        self.hide(captured)
        self.numbers[kind].setdefault(captured, len(self.numbers[kind]) + 1)
        return self.identify(kind, captured)

    def identify(self, kind, captured):
        """The made-up ID of a dataset or a document that its listing numbered before."""
        self.hide(captured)
        if captured not in self.numbers[kind]:
            raise SystemExit(f"the capture names a {kind} that its listing does not hold")
        prefix = "ds" if kind == "dataset" else "doc"
        return f"{prefix}_c{self.numbers[kind][captured]:02d}"

    def chunk(self, item):
        """Give a chunk its made-up ID and its text the first time it is met."""
        if item["id"] not in self.chunks:
            self.hide(item["id"])
            self.identify("document", item["document_id"])
            document = self.numbers["document"][item["document_id"]]
            count = sum(1 for known in self.chunks.values() if known.startswith(f"chk_c{document:02d}_"))
            self.chunks[item["id"]] = f"chk_c{document:02d}_{count + 1}"
            self.passages[item["id"]] = passage(len(self.passages) + 1)
        return self.chunks[item["id"]]

    def dataset(self, item, index):
        out = {}
        for key, value in item.items():
            if key in DATASET_KEPT:
                out[key] = keep(value, f"a dataset: {key}")
            elif key == "avatar":
                self.hide(value)
                out[key] = "" if isinstance(value, str) else value
            elif key in ("created_by", "tenant_id"):
                self.hide(value)
                out[key] = "tenant_1"
            elif key == "description":
                self.hide(value)
                out[key] = description(index, value)
            elif key == "id":
                out[key] = self.register("dataset", value)
            elif key == "name":
                self.hide(value)
                out[key] = dataset_name(index, value)
            else:
                raise SystemExit(f"a dataset has the field {key}, which has no rule")
        return out

    def document(self, item):
        document_id = self.register("document", item["id"])
        out = {}
        for key, value in item.items():
            if key in DOCUMENT_KEPT:
                out[key] = keep(value, f"a document: {key}")
            elif key == "created_by":
                self.hide(value)
                out[key] = "tenant_1"
            elif key == "dataset_id":
                out[key] = self.identify("dataset", value)
            elif key == "id":
                out[key] = document_id
            elif key in ("location", "name"):
                self.hide(value)
                out[key] = document_name(self.numbers["document"][item["id"]])
            elif key == "progress_msg":
                self.hide(value)
                out[key] = cut(value)
            elif key == "thumbnail":
                self.hide(value)
                out[key] = f"thumbnail_{document_id}.png"
            else:
                raise SystemExit(f"a document has the field {key}, which has no rule")
        return out

    def chunk_of_document(self, item):
        known = self.chunk(item)
        out = {}
        for key, value in item.items():
            if key in DOCUMENT_CHUNK_KEPT:
                out[key] = keep(value, f"a chunk of a document: {key}")
            elif key == "content":
                self.hide(value)
                out[key] = self.passages[item["id"]]
            elif key == "dataset_id":
                out[key] = self.identify("dataset", value)
            elif key == "docnm_kwd":
                self.hide(value)
                out[key] = document_name(self.numbers["document"][item["document_id"]])
            elif key == "document_id":
                out[key] = self.identify("document", value)
            elif key == "id":
                out[key] = known
            elif key == "image_id":
                self.hide(value)
                out[key] = f"img_{known}"
            else:
                raise SystemExit(f"a chunk of a document has the field {key}, which has no rule")
        return out

    def chunk_of_retrieval(self, item):
        known = self.chunk(item)
        words = tokens(self.passages[item["id"]])
        out = {}
        for key, value in item.items():
            if key in RETRIEVAL_CHUNK_KEPT:
                out[key] = keep(value, f"a chunk of a retrieval: {key}")
            elif key == "content":
                self.hide(value)
                out[key] = self.passages[item["id"]]
            elif key == "content_ltks":
                self.hide(value)
                out[key] = " ".join(words)
            elif key == "highlight":
                self.hide(value)
                out[key] = " ".join(f"<em>{word}</em>" for word in words)
            elif key == "dataset_id":
                out[key] = self.identify("dataset", value)
            elif key == "document_id":
                out[key] = self.identify("document", value)
            elif key == "document_keyword":
                self.hide(value)
                out[key] = document_name(self.numbers["document"][item["document_id"]])
            elif key == "id":
                out[key] = known
            elif key == "image_id":
                self.hide(value)
                out[key] = f"img_{known}"
            else:
                raise SystemExit(f"a chunk of a retrieval has the field {key}, which has no rule")
        return out

    def documents_found(self, item):
        """An entry of `doc_aggs`: a document and the number of its chunks."""
        out = {}
        for key, value in item.items():
            if key == "count":
                out[key] = keep(value, "a document of doc_aggs: count")
            elif key == "doc_id":
                out[key] = self.identify("document", value)
            elif key == "doc_name":
                self.hide(value)
                out[key] = document_name(self.numbers["document"][item["doc_id"]])
            else:
                raise SystemExit(f"a document of doc_aggs has the field {key}, which has no rule")
        return out


def one(calls, method, route):
    """The first call of the capture to a route, and what its path holds."""
    for call in calls:
        found = route.match(call["path"]) if isinstance(route, re.Pattern) else call["path"] == route
        if call["method"] == method and found:
            if call["status"] != 200 or not call["is_json"]:
                raise SystemExit(f"{method} {route} was not answered with JSON and HTTP 200")
            groups = list(found.groups()) if isinstance(route, re.Pattern) else []
            return call, groups
    raise SystemExit(f"the capture has no {method} {route}")


def envelope(response, data, route):
    """An answer of RAGFlow: `code` and `data` as captured, in their order."""
    if list(response) != ["code", "data"] or response["code"] != 0:
        raise SystemExit(f"{route}: the answer has the keys {list(response)}")
    return {"code": response["code"], "data": data}


def make(capture):
    """The two response sets, as text."""
    rep = Replacements()
    rep.texts.add(capture["base_url"])
    calls = capture["calls"]
    datasets_call, _ = one(calls, "GET", "/api/v1/datasets")
    documents_call, [documents_of] = one(calls, "GET", DOCUMENTS)
    chunks_call, [_, of_document] = one(calls, "GET", CHUNKS)
    plain, failed = [], []
    for call in calls:
        if call["method"] == "POST" and call["path"] == "/api/v1/retrieval" and call["status"] == 200:
            (plain if call["response"]["code"] == 0 else failed).append(call)
    plain = [call for call in plain if set(call["body"]) == RETRIEVAL_BODY]
    if len(plain) != 1 or len(failed) != 1:
        raise SystemExit(f"the capture has {len(plain)} plain and {len(failed)} failed retrievals")
    retrieval_call, failure_call = plain[0], failed[0]
    date = capture["captured_at"][:10]

    listed = datasets_call["response"]["data"]
    if not isinstance(listed, list):
        raise SystemExit("the datasets are not a list")
    datasets = [rep.dataset(item, index) for index, item in enumerate(listed, start=1)]
    if len({item["id"] for item in datasets}) != len(datasets):
        raise SystemExit("a dataset is listed twice")
    if len({item["name"] for item in datasets}) != len(datasets):
        raise SystemExit("two made-up names of datasets are equal")

    documents = documents_call["response"]["data"]
    if list(documents) != ["docs", "total"] or not isinstance(documents["docs"], list):
        raise SystemExit(f"the documents answer has the keys {list(documents)}")
    docs = [rep.document(item) for item in documents["docs"]]
    dataset_id = rep.identify("dataset", documents_of)

    chunks = chunks_call["response"]["data"]
    if list(chunks) != ["chunks", "doc", "total"]:
        raise SystemExit(f"the chunks answer has the keys {list(chunks)}")
    document_id = rep.identify("document", of_document)

    retrieval = retrieval_call["response"]["data"]
    if list(retrieval) != ["chunks", "doc_aggs", "total"]:
        raise SystemExit(f"the retrieval answer has the keys {list(retrieval)}")

    routes = [
        ("GET", "/api/v1/datasets", envelope(datasets_call["response"], datasets, "datasets")),
        ("GET", f"/api/v1/datasets/{dataset_id}/documents",
         envelope(documents_call["response"], {"docs": docs, "total": documents["total"]}, "documents")),
        ("GET", f"/api/v1/datasets/{dataset_id}/documents/{document_id}/chunks",
         envelope(chunks_call["response"], {
             "chunks": [rep.chunk_of_document(item) for item in chunks["chunks"]],
             "doc": rep.document(chunks["doc"]),
             "total": chunks["total"],
         }, "chunks")),
        ("POST", "/api/v1/retrieval", envelope(retrieval_call["response"], {
            "chunks": [rep.chunk_of_retrieval(item) for item in retrieval["chunks"]],
            "doc_aggs": [rep.documents_found(item) for item in retrieval["doc_aggs"]],
            "total": retrieval["total"],
        }, "retrieval")),
    ]
    captured = {
        "about": (
            f"The answers of the owner's instance of RAGFlow, captured on {date} (task 1.6 of the "
            "rust-rewrite spec) with `rerank_diagnose.py`: the four routes that the port uses. Field "
            "names and their order are those of the instance. IDs, names and text are replaced by "
            "`make_captured_set.py`, which also lists what is kept. The replies of a route are given "
            "in turn and the last one answers every further request."
        ),
        "routes": [{"method": method, "path": path, "body": body} for method, path, body in routes],
    }
    failure = failure_call["response"]
    if list(failure) not in (["code", "message"], ["code", "data", "message"]) or failure["code"] == 0:
        raise SystemExit(f"the failed retrieval has the keys {list(failure)}")
    rerank_failed = {
        "about": (
            f"The answer of the owner's instance to a reranked retrieval whose rerank model has a base "
            f"URL without a protocol, captured on {date} (task 1.6 of the rust-rewrite spec). This is "
            "the failure that research.md 2.6 of the spec describes and that `tools/fake_ragflow.py` "
            "of the spec reproduces."
        ),
        "routes": [{
            "method": "POST",
            "path": "/api/v1/retrieval",
            "body": {"code": failure["code"], **({"data": failure["data"]} if "data" in failure else {}),
                     "message": failure["message"]},
        }],
    }
    out = {}
    for name, data in ((f"captured_{date}.json", captured), ("retrieval_rerank_failed.json", rerank_failed)):
        text = json.dumps(data, ensure_ascii=True, indent=2) + "\n"
        for value in rep.texts:
            if value in json.dumps(data, ensure_ascii=False):
                raise SystemExit(f"{name} would hold a string of the capture of {len(value)} characters")
        out[name] = text
    return out


def main():
    args = [arg for arg in sys.argv[1:] if arg != "--check"]
    if len(args) != 1:
        print("usage: make_captured_set.py <capture.json> [--check]")
        return 2
    path = Path(args[0])
    if path.resolve().is_relative_to(ROOT):
        raise SystemExit("the capture stays outside the repository")
    with open(path, encoding="utf-8") as handle:
        capture = json.load(handle)
    files = make(capture)
    for name, text in files.items():
        target = HERE / name
        if "--check" in sys.argv[1:]:
            if not target.exists() or target.read_text(encoding="utf-8") != text:
                raise SystemExit(f"{name} differs from what the capture gives")
            print(f"{name}: equal to the capture")
        else:
            target.write_text(text, encoding="utf-8", newline="\n")
            print(f"{name}: {len(text)} characters")
    return 0


if __name__ == "__main__":
    sys.exit(main())
