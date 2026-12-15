#!/usr/bin/env python3
"""Tiny fake RAGFlow for testing rerank_diagnose.py offline.

Serves the shapes of a Python-era RAGFlow release and one failing rerank model whose
stored base URL has no scheme, plus one working rerank model.

Usage: python fake_ragflow.py <port>
"""
import json
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

CHUNKS = [
    {"id": f"c{i}", "content": f"TOPSECRET passage number {i} " * 12, "document_id": "doc1",
     "document_keyword": "secret-report.pdf", "dataset_id": "ds1", "similarity": 0.9 - i * 0.05,
     "vector_similarity": 0.8 - i * 0.03, "term_similarity": 0.5, "positions": [""]}
    for i in range(1, 6)
]


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def _send(self, payload, status=200):
        raw = json.dumps(payload).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        path, _, query = self.path.partition("?")
        if self.headers.get("Authorization") != "Bearer test-key-0123456789":
            return self._send({"code": 401, "message": "Unauthorized"}, 401)
        if path == "/api/v1/datasets":
            return self._send({"code": 0, "data": [{"id": "ds1", "name": "Demo KB", "chunk_count": 12,
                                                     "document_count": 1, "embedding_model": "bge-large"}], "total": 1})
        if path == "/v1/system/version":
            return self._send({"code": 0, "data": {"ragflow_version": "v0.25.1"}})
        if path == "/v1/system/status":
            return self._send({"code": 0, "data": {"es": {"status": "green"}, "doc_engine": "elasticsearch"}})
        if path == "/v1/llm/my_llms":
            return self._send({"code": 0, "data": {
                "Cohere": {"tags": [], "llm": [{"id": 1, "type": "rerank", "name": "rerank-multilingual-v3.0",
                                                 "used_token": 0, "api_base": "gw.internal/v1", "max_tokens": 8192, "status": "1"},
                                                 {"id": 4, "type": "rerank", "name": "missing-model",
                                                  "used_token": 0, "api_base": "", "max_tokens": 8192, "status": "1"}]},
                "OpenAI-API-Compatible": {"tags": [], "llm": [{"id": 2, "type": "rerank", "name": "working-rerank",
                                                               "used_token": 0, "api_base": "https://api.example.invalid/v1/rerank",
                                                               "max_tokens": 8192, "status": "1"},
                                                              {"id": 3, "type": "embedding", "name": "bge-large",
                                                               "used_token": 0, "api_base": "", "max_tokens": 8192, "status": "1"}]}}})
        if path == "/api/v1/datasets/ds1/documents":
            return self._send({"code": 0, "data": {"docs": [{"id": "doc1", "name": "secret-report.pdf",
                                                              "chunk_count": 12, "size": 7, "update_time": 1728897061948}],
                                                    "total_datasets": 1}})
        if path == "/api/v1/datasets/ds1/documents/doc1/chunks":
            return self._send({"code": 0, "data": {"chunks": [dict(CHUNKS[0], id="k1")], "doc": {"id": "doc1"}, "total": 12}})
        return self._send({"code": 102, "message": f"no route for {path}"})

    def do_POST(self):
        length = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(length) or b"{}")
        if self.headers.get("Authorization") != "Bearer test-key-0123456789":
            return self._send({"code": 401, "message": "Unauthorized"}, 401)
        if self.path != "/api/v1/retrieval":
            return self._send({"code": 102, "message": "no route"})
        rerank = body.get("rerank_id")
        if rerank == "rerank-multilingual-v3.0":
            # What RAGFlow returns when the rerank provider's URL has no scheme.
            return self._send({"code": 100, "message": "UnsupportedProtocol(\"Request URL is missing an 'http://' or 'https://' protocol.\")"})
        if rerank == "missing-model":
            return self._send({"code": 100, "message": "Model rerank missing-model not found"})
        page, size = int(body.get("page", 1)), int(body.get("page_size", 30))
        if rerank and page != 1:
            return self._send({"code": 100, "message": "Pagination is not supported when rerank_mdl is specified. Please set page=1 to retrieve the top 5 results."})
        candidates = int(body.get("rerank_candidates_count", 64))
        if page * size > candidates:
            return self._send({"code": 102, "message": f"`rerank_candidates_count` must be at least `page` multiplied by `page_size` ({page * size})"})
        chunks = CHUNKS if not rerank else list(reversed(CHUNKS))
        return self._send({"code": 0, "data": {"total": len(chunks), "chunks": chunks[:size], "doc_aggs": {}}})


if __name__ == "__main__":
    HTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
