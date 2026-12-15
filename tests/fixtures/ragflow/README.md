# RAGFlow responses

The files here hold answers of RAGFlow for the tests of the Rust port. Each file is a
response set: the routes with the replies RAGFlow gives, the first reply first and the last
one for every further request of the route.

| File | Holds |
|---|---|
| `documented_v1x.json` | the success shapes that the HTTP API reference of RAGFlow documents for v1.x, with neutral IDs, names and text |
| `documented_v1x_errors.json` | the failure bodies that the reference documents, sent with HTTP 200 |
| `retrieval_rerank_failed.json` | the answer of the owner's instance to a reranked retrieval whose rerank model has a base URL without a protocol |
| `captured_2026-12-15.json` | the answers of the owner's instance to the four routes that the port uses, with IDs, names and text replaced |

The tests of the Rust port replay a set through the fake RAGFlow of `tests/fake_ragflow.rs`,
and `record_tool_text.py` in `../v0.2.1/` replays a set with the replies of a case in place
of those of the set; its cases named `captured-shape` run against the captured set.

`make_captured_set.py` makes the captured set and the rerank failure from a capture of
`rerank_diagnose.py` (task 1.6 of the rust-rewrite spec), which stays outside the
repository. To make them again, or to check that they equal what the capture gives:

    uv run --locked python tests/fixtures/ragflow/make_captured_set.py <capture.json> [--check]

Its docstring lists what is replaced and what is kept. A field of the capture without a
rule stops it, so a capture of another shape is read before any of it is written. When
reranking is taken up again, a reranked answer becomes a fixture the same way, with rules
for its fields.
