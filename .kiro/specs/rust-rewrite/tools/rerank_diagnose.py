#!/usr/bin/env python3
"""Read-only diagnosis of reranking against a live RAGFlow instance.

Reads RAGFLOW_BASE_URL, RAGFLOW_API_KEY and RAGFLOW_DEFAULT_RERANK exactly like the MCP
server (RAGFLOW_CONFIG_PATH or ./config.json, environment overrides). Sends GET requests
and POST /api/v1/retrieval only, and changes nothing on the server.

Never prints the API key, a provider key, a query or document text. It prints structure,
scores and RAGFlow's own messages.

Usage, from the repository root:

    uv run --locked python .kiro/specs/rust-rewrite/tools/rerank_diagnose.py [capture.json]

Every request and response is written to the capture file with long strings shortened. The
capture keeps dataset and document names and the start of a few chunks, so it is written
outside the repository unless a path is given. Treat it like the data it came from.
"""
import json
import os
import re
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

UA = "ragflow-mcp-rerank-diagnosis/0.1 (local, read-only)"
MAX_STRING = 120  # strings longer than this are shortened in the capture
KNOWN_URL_ERROR = "missing an 'http://' or 'https://' protocol"


def settings():
    """Same precedence as ragflow_claude_mcp.server.get_ragflow_client."""
    path = os.getenv("RAGFLOW_CONFIG_PATH", "config.json")
    file_cfg = {}
    if os.path.exists(path):
        with open(path, "r", encoding="utf-8") as f:
            file_cfg = json.load(f)
        if not isinstance(file_cfg, dict):
            raise SystemExit("config.json must contain a JSON object")

    def get(key, default=None):
        return os.getenv(key, file_cfg.get(key, default))

    return path, file_cfg, get


def shorten(value):
    """Copy a JSON value, cutting long strings and marking the original length."""
    if isinstance(value, str):
        return value if len(value) <= MAX_STRING else f"{value[:MAX_STRING]}…[{len(value)} chars]"
    if isinstance(value, list):
        return [shorten(v) for v in value]
    if isinstance(value, dict):
        return {k: shorten(v) for k, v in value.items()}
    return value


class Session:
    def __init__(self, base, key, extra_headers=None):
        self.base, self.key, self.extra = base, key, extra_headers or {}
        self.capture = []

    def call(self, method, path, params=None, body=None, redacted_body=None, timeout=120):
        url = self.base + path
        if params:
            url += "?" + urllib.parse.urlencode(params)
        data = json.dumps(body).encode("utf-8") if body is not None else None
        req = urllib.request.Request(url, data=data, method=method)
        req.add_header("Authorization", f"Bearer {self.key}")
        req.add_header("Content-Type", "application/json")
        req.add_header("User-Agent", UA)
        for name, value in self.extra.items():
            req.add_header(name, value)
        record = {"method": method, "path": path, "params": params,
                  "body": redacted_body if redacted_body is not None else body}
        self.capture.append(record)
        started = time.perf_counter()
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                status, raw = resp.status, resp.read()
        except urllib.error.HTTPError as e:
            status, raw = e.code, e.read()
        except Exception as e:  # connection refused, timeout, DNS
            record["transport_error"] = f"{type(e).__name__}: {e}"
            return {"ok": False, "error": f"{type(e).__name__}: {e}"}
        record["status"] = status
        record["elapsed_ms"] = round((time.perf_counter() - started) * 1000)
        record["bytes"] = len(raw)
        try:
            parsed = json.loads(raw.decode("utf-8", "replace"))
        except ValueError:
            parsed = None
        if parsed is None:
            record["is_json"] = False
            record["body_prefix"] = raw[:200].decode("utf-8", "replace")
        else:
            record["is_json"] = True
            record["response"] = shorten(parsed)
        return {"ok": True, "status": status, "json": parsed, "ms": record["elapsed_ms"]}


def parts(result):
    """RAGFlow answers application errors with HTTP 200 and a non-zero code."""
    json_body = result.get("json")
    if not isinstance(json_body, dict):
        return None, None, None
    return json_body.get("code"), json_body.get("message"), json_body.get("data")


def retrieval(session, dataset_ids, question, label, **fields):
    """POST /api/v1/retrieval with the body the MCP server sends, plus `fields`.

    A key that starts with "_" never reaches RAGFlow. `_without` names keys to drop, so
    `_knn_top_k` can replace the deprecated `top_k`.
    """
    drop = set(fields.pop("_without", ()))
    body = {
        "question": question,
        "dataset_ids": dataset_ids,
        "top_k": 1024,
        "similarity_threshold": 0.2,
        "page": 1,
        "page_size": 5,
    }
    body.update(fields)
    for key in drop:
        body.pop(key, None)
    redacted = dict(body, question="<query>")
    result = session.call("POST", "/api/v1/retrieval", body=body, redacted_body=redacted)
    session.capture[-1]["label"] = label
    return result


def describe(data):
    """Scores only: no content leaves this function."""
    if not isinstance(data, dict):
        return "data is " + type(data).__name__
    chunks = data.get("chunks")
    if not isinstance(chunks, list):
        return f"data keys {sorted(data)}"
    scores = [
        round(float(c.get("similarity")), 4)
        for c in chunks[:5]
        if isinstance(c, dict) and isinstance(c.get("similarity"), (int, float))
    ]
    return f"total={data.get('total')!r} chunks={len(chunks)} top similarity={scores}"


def show(label, result):
    if not result.get("ok"):
        print(f"  {label:<46} CANNOT REACH RAGFLOW  {result['error']}")
        return None
    code, message, data = parts(result)
    if code is None:
        print(f"  {label:<46} HTTP {result['status']}, body is not a RAGFlow result  ({result['ms']} ms)")
    elif code == 0:
        print(f"  {label:<46} code 0  {describe(data)}  ({result['ms']} ms)")
    else:
        print(f"  {label:<46} code {code}  {message}  ({result['ms']} ms)")
    return code


def field_list(items):
    return sorted(items[0]) if items and isinstance(items[0], dict) else []


def main():
    capture_path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(tempfile.gettempdir(), "rerank_capture.json")
    path, file_cfg, get = settings()
    base = (get("RAGFLOW_BASE_URL") or "").rstrip("/")
    key = (get("RAGFLOW_API_KEY") or "").strip()
    default_rerank = (get("RAGFLOW_DEFAULT_RERANK", "rerank-multilingual-v3.0") or "").strip()
    cf_id, cf_secret = get("CF_ACCESS_CLIENT_ID"), get("CF_ACCESS_CLIENT_SECRET")
    extra = {"CF-Access-Client-Id": cf_id, "CF-Access-Client-Secret": cf_secret} if cf_id and cf_secret else {}

    print("== settings")
    print(f"  config file        : {path} ({'found' if file_cfg else 'not found'})")
    print(f"  base URL           : {base or '(missing)'}")
    print(f"  API key            : {'set, ' + str(len(key)) + ' characters' if key else '(missing)'}")
    print(f"  default rerank     : {default_rerank or '(none)'}")
    print(f"  Cloudflare Access  : {'headers will be sent' if extra else 'not configured'}")
    if not base or not key:
        print("\nRAGFLOW_BASE_URL and RAGFLOW_API_KEY must be set in config.json or environment variables")
        return 2

    session = Session(base, key, extra)

    print("\n== reachability and version")
    listing = session.call("GET", "/api/v1/datasets", params={"page": 1, "page_size": 100})
    code, message, data = parts(listing) if listing.get("ok") else (None, None, None)
    if not listing.get("ok"):
        print(f"  cannot reach RAGFlow: {listing['error']}")
        return 2
    if code != 0:
        print(f"  RAGFlow answered HTTP {listing['status']} code {code!r}: {message}")
        if listing["status"] in (401, 403):
            print("  check the API key, and the Cloudflare service token if the instance is behind Access")
        return 2
    for probe in ("/v1/system/version", "/v1/system/status"):
        p = session.call("GET", probe)
        if p.get("ok") and isinstance(p.get("json"), dict):
            pd = p["json"].get("data")
            flags = {k: v for k, v in pd.items() if isinstance(v, str) and len(v) < 60} if isinstance(pd, dict) else pd
            print(f"  {probe:<22} HTTP {p['status']} code {p['json'].get('code')!r} {flags}")
        else:
            print(f"  {probe:<22} {p.get('error', 'HTTP ' + str(p.get('status')) + ', not JSON')}")
    datasets = data if isinstance(data, list) else []
    print(f"  {'datasets list':<22} HTTP {listing['status']}, {len(datasets)} dataset(s) on page 1, top-level keys {sorted(listing['json'])}")

    print("\n== datasets")
    for d in datasets[:30]:
        if isinstance(d, dict):
            print(f"  {str(d.get('name'))[:56]:<56} chunks={d.get('chunk_count', '?')} docs={d.get('document_count', '?')} embedding={d.get('embedding_model') or '?'}")
    usable = [d for d in datasets if isinstance(d, dict) and d.get("id") and (d.get("chunk_count") or 0) > 0]
    if not usable:
        print("  no dataset with chunks: load and parse at least one document before running this diagnosis")
        return 2
    dataset = usable[0]
    dataset_id, dataset_name = dataset["id"], dataset.get("name")

    print("\n== models configured in RAGFlow (this endpoint returns no keys)")
    rerank_models = []
    models = session.call("GET", "/v1/llm/my_llms", params={"include_details": "true"})
    mcode, mmessage, mdata = parts(models) if models.get("ok") else (None, None, None)
    if not models.get("ok"):
        print(f"  cannot reach the model list: {models['error']}")
    elif mcode == 0 and isinstance(mdata, dict):
        for factory, group in mdata.items():
            for model in (group or {}).get("llm", []):
                if model.get("type") == "rerank":
                    rerank_models.append(model)
                    print(f"  RERANK   factory={factory!r:<22} model={model.get('name')!r} api_base={model.get('api_base')!r}")
                else:
                    print(f"  {str(model.get('type')):<8} factory={factory!r:<22} model={model.get('name')!r}")
        for model in rerank_models:
            api_base = (model.get("api_base") or "").strip()
            if api_base and not api_base.lower().startswith(("http://", "https://")):
                print(f"  -> the base URL of rerank model {model.get('name')!r} has no scheme, so RAGFlow cannot call it")
    else:
        print(f"  model list not readable on this version: HTTP {models['status']} code {mcode!r} {mmessage or ''}")

    print(f"\n== choosing a document in dataset {str(dataset_name)[:40]!r}")
    docs_result = session.call("GET", f"/api/v1/datasets/{dataset_id}/documents", params={"page": 1, "page_size": 30})
    _, dmessage, ddata = parts(docs_result) if docs_result.get("ok") else (None, None, None)
    docs = ddata.get("docs", []) if isinstance(ddata, dict) else []
    if not docs_result.get("ok"):
        print(f"  cannot list documents: {docs_result['error']}")
        return 2
    if not docs:
        print(f"  no document listed: {dmessage!r}")
        return 2
    doc = next((x for x in docs if isinstance(x, dict) and (x.get("chunk_count") or 0) > 0), docs[0])
    chunks_result = session.call("GET", f"/api/v1/datasets/{dataset_id}/documents/{doc['id']}/chunks", params={"page": 1, "page_size": 3})
    _, cmessage, cdata = parts(chunks_result) if chunks_result.get("ok") else (None, None, None)
    first_chunks = cdata.get("chunks", []) if isinstance(cdata, dict) else []
    text = next((c.get("content") or c.get("content_with_weight") for c in first_chunks
                 if isinstance(c, dict) and (c.get("content") or c.get("content_with_weight"))), "")
    question = " ".join(re.findall(r"\w+", text)[:9])
    print(f"  document with {doc.get('chunk_count')} chunks, chunk fields {field_list(first_chunks)}")
    print(f"  query built from its first chunk: {len(question)} characters (not shown)")
    if len(question) < 2:
        print(f"  the first chunk has no usable text ({cmessage!r}); cannot build a query")
        return 2

    print("\n== retrieval (query and text are not shown)")
    ids = [dataset_id]
    plain = retrieval(session, ids, question, "plain")
    show("plain", plain)
    _, _, pdata = parts(plain)
    if isinstance(pdata, dict):
        print(f"  shape: data keys {sorted(pdata)}; doc_aggs is {type(pdata.get('doc_aggs')).__name__}; chunks is {type(pdata.get('chunks')).__name__}")
        print(f"  chunk fields: {field_list(pdata.get('chunks'))}")

    candidates = [default_rerank] if default_rerank else []
    candidates += [m.get("name") for m in rerank_models if m.get("name") and m.get("name") not in candidates]
    outcomes, working = {}, None
    for name in candidates:
        result = retrieval(session, ids, question, f"rerank_id={name}", rerank_id=name)
        code = show(f"rerank_id={name!r}", result)
        outcomes[name] = (code, parts(result)[1])
        if code == 0 and working is None:
            working = name
    if not candidates:
        print("  no rerank model to try: set RAGFLOW_DEFAULT_RERANK or add a rerank model in RAGFlow")

    if working:
        print(f"\n== rerank request rules, with rerank_id={working!r}")
        show("rerank + page=2", retrieval(session, ids, question, "rerank page 2", rerank_id=working, page=2))
        show("rerank + page_size=100", retrieval(session, ids, question, "rerank page_size 100", rerank_id=working, page_size=100))
        show("rerank + page_size=100, candidates=100", retrieval(session, ids, question, "rerank page_size 100 candidates 100", rerank_id=working, page_size=100, rerank_candidates_count=100))
        show("rerank + candidates=10", retrieval(session, ids, question, "rerank candidates 10", rerank_id=working, rerank_candidates_count=10))
        again = retrieval(session, ids, question, "rerank again", rerank_id=working)
        _, _, rdata = parts(again)
        if isinstance(pdata, dict) and isinstance(rdata, dict):
            order = lambda chunks: [c.get("id") or c.get("chunk_id") for c in (chunks or [])]
            print(f"  same top-5 order as plain retrieval: {order(pdata.get('chunks')) == order(rdata.get('chunks'))}")
    elif candidates:
        print("\n== rerank request rules cannot be probed: no rerank model answered with code 0")

    print("\n== field acceptance on this RAGFlow version (plain retrieval)")
    show("knn_top_k instead of top_k", retrieval(session, ids, question, "knn_top_k", knn_top_k=512, _without=("top_k",)))
    show("rerank_candidates_count", retrieval(session, ids, question, "candidates on plain", rerank_candidates_count=10))

    print("\n== reading")
    for name, (code, message) in outcomes.items():
        message = str(message or "")
        if code == 0:
            print(f"  rerank_id={name!r}: reranking works on this instance")
        elif code is None:
            print(f"  rerank_id={name!r}: no RAGFlow result, see above")
        elif KNOWN_URL_ERROR in message:
            model = next((x for x in rerank_models if x.get("name") == name), {})
            print(f"  rerank_id={name!r}: RAGFlow cannot reach the rerank provider; the stored base URL is {model.get('api_base')!r}")
            print("     fix in RAGFlow: set this model's base URL to a full address that starts with http:// or https://")
        elif "not found" in message.lower():
            print(f"  rerank_id={name!r}: no rerank model of that name is configured in RAGFlow; configured: {[x.get('name') for x in rerank_models]}")
        else:
            print(f"  rerank_id={name!r}: RAGFlow failed inside the search; its server log holds the traceback")

    with open(capture_path, "w", encoding="utf-8") as f:
        json.dump({
            "captured_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "base_url": base, "default_rerank": default_rerank, "rerank_models": rerank_models,
            "dataset": {"id": dataset_id, "name": dataset_name}, "calls": session.capture,
        }, f, indent=2, ensure_ascii=False)
    print(f"\ncapture written to {capture_path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
