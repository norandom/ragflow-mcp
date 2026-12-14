# RAGFlow responses

The files here hold answers of RAGFlow for the tests of the Rust port. Each file is a
response set: the routes with the replies RAGFlow gives, the first reply first and the last
one for every further request of the route.

| File | Holds |
|---|---|
| `documented_v1x.json` | the success shapes that the HTTP API reference of RAGFlow documents for v1.x, with neutral IDs, names and text |
| `documented_v1x_errors.json` | the failure bodies that the reference documents, sent with HTTP 200 |
| `retrieval_rerank_failed.json` | the answer to a reranked retrieval whose rerank model has a base URL without a protocol |

The tests of the Rust port replay a set through the fake RAGFlow of `tests/fake_ragflow.rs`,
and `record_tool_text.py` in `../v0.2.1/` replays a set with the replies of a case in place
of those of the set. The responses captured from the owner's instance (task 1.6 of the
rust-rewrite spec), with document text and names replaced, are added here as further sets.
