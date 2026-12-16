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

The tests of the Rust port replay a set through the fake RAGFlow of `tests/fake_ragflow.rs`. The
cases named `captured-shape` in `../v0.2.1/` run against the captured set.

`captured_2026-12-15.json` and `retrieval_rerank_failed.json` were made from a capture of the
owner's instance with two scripts of the time, `rerank_diagnose.py` for the capture and
`make_captured_set.py` for the set. Both were removed with the Python implementation on
2026-12-16 and are in the history of the repository up to commit `e458cb4`; the capture
itself stays outside the repository. A field of the capture without a rule stopped the
making, so a capture of another shape is read before any of it is written. When reranking is
taken up again, a reranked answer becomes a fixture the same way, with rules for its fields.
