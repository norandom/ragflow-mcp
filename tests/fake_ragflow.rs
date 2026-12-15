//! Fake RAGFlow for the integration tests.
//!
//! It serves the HTTP API of the Python-era RAGFlow release from an [`Instance`] that a test
//! scripts: the datasets, the documents of each dataset and the chunks of each document. Every
//! request is recorded, and a test can replace the answer of any route, for example with a
//! failed reranking response or a closed connection.
//!
//! Other integration tests include this file as a module:
//!
//! ```ignore
//! #[path = "fake_ragflow.rs"]
//! mod fake_ragflow;
//! ```

// A test binary that includes both fakes loads the shared module twice, once per fake;
// each copy is the server of its fake.
#[allow(clippy::duplicate_mod)]
#[path = "common/mod.rs"]
pub mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value as Json, json};

use common::{FakeHttp, RecordedRequest, Reply};

/// What the fake serves.
#[derive(Clone, Debug, Default)]
pub struct Instance {
    /// Every dataset, in the order the listing returns them.
    pub datasets: Vec<Json>,
    /// The documents of each dataset, by dataset ID.
    pub documents: BTreeMap<String, Vec<Json>>,
    /// The chunks of each document, by dataset ID and document ID.
    pub chunks: BTreeMap<String, BTreeMap<String, Vec<Json>>>,
}

impl Instance {
    /// Two datasets, two documents in the first and three chunks in its first document.
    pub fn demo() -> Self {
        Self {
            datasets: vec![
                json!({"id": "ds1", "name": "Demo KB", "chunk_count": 3, "document_count": 2,
                       "embedding_model": "bge-large"}),
                json!({"id": "ds2", "name": "Legal", "chunk_count": 0, "document_count": 0,
                       "embedding_model": "bge-large"}),
            ],
            documents: BTreeMap::from([(
                "ds1".to_owned(),
                vec![
                    json!({"id": "doc1", "name": "secret-report.pdf", "chunk_count": 3, "size": 7,
                           "create_time": 1_728_897_061_948_u64, "update_time": 1_728_897_061_948_u64}),
                    json!({"id": "doc2", "name": "Q4 2024 summary.docx", "chunk_count": 0,
                           "size": 90_211, "create_time": 1_730_000_000_000_u64,
                           "update_time": 1_735_689_600_000_u64}),
                ],
            )]),
            chunks: BTreeMap::from([(
                "ds1".to_owned(),
                BTreeMap::from([(
                    "doc1".to_owned(),
                    vec![
                        chunk(
                            "c1",
                            "Passage 1 — Müller café",
                            "secret-report.pdf",
                            0.9,
                            0.8,
                        ),
                        chunk("c2", "Passage two", "secret-report.pdf", 0.85, 0.75),
                        chunk("c3", "Passage three", "secret-report.pdf", 0.8, 0.7),
                    ],
                )]),
            )]),
        }
    }
}

fn chunk(id: &str, content: &str, document: &str, similarity: f64, vector_similarity: f64) -> Json {
    json!({
        "id": id,
        "content": content,
        "content_with_weight": content,
        "document_id": "doc1",
        "doc_id": "doc1",
        "document_keyword": document,
        "dataset_id": "ds1",
        "similarity": similarity,
        "vector_similarity": vector_similarity,
        "term_similarity": 0.5,
        "positions": [""],
    })
}

struct State {
    instance: Arc<Mutex<Instance>>,
    /// The `Authorization` header a request must carry; `None` when any request is allowed.
    bearer: Arc<Mutex<Option<String>>>,
}

impl State {
    fn answer(&self, request: &RecordedRequest) -> Reply {
        let authorized = {
            let bearer = self.bearer.lock().expect("bearer setting poisoned");
            bearer
                .as_deref()
                .is_none_or(|expected| request.header("authorization") == Some(expected))
        };
        if !authorized {
            return Reply::json(401, &json!({"code": 401, "message": "Unauthorized"}));
        }

        let segments: Vec<&str> = request
            .path
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        match (request.method.as_str(), segments.as_slice()) {
            ("GET", ["api", "v1", "datasets"]) => self.list_datasets(request),
            ("GET", ["api", "v1", "datasets", dataset, "documents"]) => {
                self.list_documents(dataset, request)
            }
            (
                "GET",
                [
                    "api",
                    "v1",
                    "datasets",
                    dataset,
                    "documents",
                    document,
                    "chunks",
                ],
            ) => self.list_chunks(dataset, document),
            ("POST", ["api", "v1", "retrieval"]) => self.retrieve(request),
            _ => Reply::json(
                404,
                &json!({"code": 102, "message": format!("no route for {} {}", request.method, request.path)}),
            ),
        }
    }

    fn list_datasets(&self, request: &RecordedRequest) -> Reply {
        let instance = self.instance.lock().expect("instance poisoned");
        let total = instance.datasets.len();
        Reply::json(
            200,
            &json!({"code": 0, "data": page(&instance.datasets, request), "total": total}),
        )
    }

    fn list_documents(&self, dataset: &str, request: &RecordedRequest) -> Reply {
        let instance = self.instance.lock().expect("instance poisoned");
        match instance.documents.get(dataset) {
            Some(documents) => Reply::json(
                200,
                &json!({"code": 0, "data": {"docs": page(documents, request), "total": documents.len()}}),
            ),
            None => Reply::json(
                404,
                &json!({"code": 102, "message": format!("Dataset {dataset} not found")}),
            ),
        }
    }

    fn list_chunks(&self, dataset: &str, document: &str) -> Reply {
        let instance = self.instance.lock().expect("instance poisoned");
        match instance
            .chunks
            .get(dataset)
            .and_then(|documents| documents.get(document))
        {
            Some(chunks) => Reply::json(
                200,
                &json!({"code": 0, "data": {"chunks": chunks, "doc": {"id": document}, "total": chunks.len()}}),
            ),
            None => Reply::json(
                404,
                &json!({"code": 102, "message": format!("Document {document} not found in dataset {dataset}")}),
            ),
        }
    }

    fn retrieve(&self, request: &RecordedRequest) -> Reply {
        let instance = self.instance.lock().expect("instance poisoned");
        let body = request.body_json().unwrap_or_else(|| json!({}));
        let requested = body["dataset_ids"].as_array();
        let datasets: Vec<&str> = match requested {
            Some(ids) => ids.iter().filter_map(Json::as_str).collect(),
            None => instance.chunks.keys().map(String::as_str).collect(),
        };
        let document_ids: Vec<&str> = body["document_ids"]
            .as_array()
            .map(|ids| ids.iter().filter_map(Json::as_str).collect())
            .unwrap_or_default();

        let mut chunks = Vec::new();
        for dataset in datasets {
            for (document, document_chunks) in instance.chunks.get(dataset).into_iter().flatten() {
                if document_ids.is_empty() || document_ids.contains(&document.as_str()) {
                    chunks.extend(document_chunks.iter().cloned());
                }
            }
        }
        let total = chunks.len();
        let page_size = body["page_size"].as_u64().unwrap_or(30);
        let page_number = body["page"].as_u64().unwrap_or(1);
        let start = page_number.saturating_sub(1).saturating_mul(page_size) as usize;
        let chunks = chunks.get(start..).unwrap_or_default();
        let chunks = &chunks[..chunks.len().min(page_size as usize)];
        Reply::json(
            200,
            &json!({"code": 0, "data": {"total": total, "chunks": chunks, "doc_aggs": {}}}),
        )
    }
}

/// The items of one page of a listing, as the `page` and `page_size` query parameters ask.
fn page<'a>(items: &'a [Json], request: &RecordedRequest) -> &'a [Json] {
    let number = query_param(request, "page")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(1);
    let size = query_param(request, "page_size")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(30);
    let start = number.saturating_sub(1).saturating_mul(size) as usize;
    let rest = items.get(start..).unwrap_or_default();
    &rest[..rest.len().min(size as usize)]
}

/// The value of a query parameter, as sent; `None` when it is absent.
fn query_param<'a>(request: &'a RecordedRequest, name: &str) -> Option<&'a str> {
    request
        .query
        .as_deref()?
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value)
}

/// A fake RAGFlow on an ephemeral port of localhost.
pub struct FakeRagflow {
    http: FakeHttp,
    instance: Arc<Mutex<Instance>>,
    bearer: Arc<Mutex<Option<String>>>,
}

impl FakeRagflow {
    /// Starts a fake that serves [`Instance::demo`].
    pub fn start() -> Self {
        Self::serving(Instance::demo())
    }

    /// Starts a fake that serves the given instance.
    pub fn serving(instance: Instance) -> Self {
        let http = FakeHttp::start();
        let instance = Arc::new(Mutex::new(instance));
        let bearer = Arc::new(Mutex::new(None));
        let state = Arc::new(State {
            instance: instance.clone(),
            bearer: bearer.clone(),
        });
        http.fallback(move |request| state.answer(request));
        Self {
            http,
            instance,
            bearer,
        }
    }

    /// `http://127.0.0.1:{port}`, without a trailing slash.
    pub fn base_url(&self) -> String {
        self.http.base_url()
    }

    /// Makes the fake serve the given instance from now on.
    pub fn serve(&self, instance: Instance) {
        *self.instance.lock().expect("instance poisoned") = instance;
    }

    /// Answers only requests whose `Authorization` header is `Bearer {token}`.
    pub fn require_bearer(&self, token: &str) {
        *self.bearer.lock().expect("bearer setting poisoned") = Some(format!("Bearer {token}"));
    }

    /// Answers every request with that method and path with the given reply.
    pub fn reply_to(&self, method: &str, path: &str, reply: Reply) {
        self.http.route(method, path, move |_| reply.clone());
    }

    /// Answers requests with that method and path with these JSON bodies, in the order of
    /// the requests and with status 200; once the list is used up, the last body again.
    pub fn script(&self, method: &str, path: &str, bodies: &[Json]) {
        assert!(!bodies.is_empty(), "a script needs a body");
        let replies: Vec<Reply> = bodies.iter().map(|body| Reply::json(200, body)).collect();
        self.script_replies(method, path, &replies);
    }

    /// Answers requests with that method and path with these replies, in the order of the
    /// requests; once the list is used up, the last reply again.
    pub fn script_replies(&self, method: &str, path: &str, replies: &[Reply]) {
        assert!(!replies.is_empty(), "a script needs a reply");
        let remaining = Arc::new(Mutex::new(replies.to_vec()));
        self.http.route(method, path, move |_| {
            let mut remaining = remaining.lock().expect("scripted replies poisoned");
            if remaining.len() > 1 {
                remaining.remove(0)
            } else {
                remaining[0].clone()
            }
        });
    }

    /// Answers with that status and no body.
    pub fn fail_with_status(&self, method: &str, path: &str, status: u16) {
        self.reply_to(method, path, Reply::text(status, ""));
    }

    /// Answers 200 with a body that is not JSON.
    pub fn send_invalid_body(&self, method: &str, path: &str) {
        self.reply_to(
            method,
            path,
            Reply::text(200, "<html>upstream unavailable</html>"),
        );
    }

    /// Answers 200 with a body that carries that `code` and `message`, as RAGFlow reports an
    /// error of the application itself.
    pub fn send_code(&self, method: &str, path: &str, code: i64, message: &str) {
        self.reply_to(
            method,
            path,
            Reply::json(200, &json!({"code": code, "message": message})),
        );
    }

    /// Accepts the connection and closes it without answering.
    pub fn close_connection_on(&self, method: &str, path: &str) {
        self.reply_to(method, path, Reply::close_connection());
    }

    /// Accepts the connection and never answers.
    pub fn hang_on(&self, method: &str, path: &str) {
        self.reply_to(method, path, Reply::hang());
    }

    /// Every recorded request, oldest first.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.http.requests()
    }

    /// The recorded requests with that method and path, oldest first.
    pub fn requests_to(&self, method: &str, path: &str) -> Vec<RecordedRequest> {
        self.http
            .requests()
            .into_iter()
            .filter(|request| request.method == method && request.path == path)
            .collect()
    }

    /// Forgets every recorded request.
    pub fn clear_requests(&self) {
        self.http.clear_requests();
    }
}

#[cfg(test)]
mod tests {
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;

    use serde_json::json;

    use super::common::{FakeHttp, Reply};
    use super::{FakeRagflow, Instance, query_param};

    const KEY: &str = "test-key-0123456789";

    fn client(timeout: Duration) -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(timeout)
            .build()
            .expect("HTTP client")
    }

    async fn get(url: &str) -> reqwest::Response {
        client(Duration::from_secs(10))
            .get(url)
            .header("Authorization", format!("Bearer {KEY}"))
            .header("User-Agent", "RAGFlow-MCP-Server/1.0.0")
            .send()
            .await
            .expect("the fake answers")
    }

    #[tokio::test]
    async fn answers_a_route_with_the_scripted_replies_in_order() {
        let fake = FakeRagflow::start();
        let url = format!("{}/api/v1/datasets", fake.base_url());
        fake.script_replies(
            "GET",
            "/api/v1/datasets",
            &[
                Reply::json(200, &json!({"code": 0, "data": [{"id": "x"}], "total": 1})),
                Reply::text(503, "later"),
            ],
        );

        let first = get(&url)
            .await
            .json::<serde_json::Value>()
            .await
            .expect("JSON");
        assert_eq!(first["data"][0]["id"], "x");
        assert_eq!(get(&url).await.status(), 503);
        assert_eq!(get(&url).await.status(), 503, "the last reply again");
    }

    #[tokio::test]
    async fn serves_the_scripted_dataset_pages() {
        let fake = FakeRagflow::start();
        let first = get(&format!(
            "{}/api/v1/datasets?page=1&page_size=1",
            fake.base_url()
        ))
        .await
        .json::<serde_json::Value>()
        .await
        .expect("JSON");
        assert_eq!(first["total"], 2);
        assert_eq!(first["data"][0]["id"], "ds1");
        assert_eq!(first["data"].as_array().map(Vec::len), Some(1));

        let second = get(&format!(
            "{}/api/v1/datasets?page=2&page_size=1",
            fake.base_url()
        ))
        .await
        .json::<serde_json::Value>()
        .await
        .expect("JSON");
        assert_eq!(second["data"][0]["id"], "ds2");

        let beyond = get(&format!(
            "{}/api/v1/datasets?page=3&page_size=1",
            fake.base_url()
        ))
        .await
        .json::<serde_json::Value>()
        .await
        .expect("JSON");
        assert_eq!(beyond["data"], json!([]));
    }

    #[tokio::test]
    async fn serves_the_instance_a_test_scripts() {
        let fake = FakeRagflow::start();
        fake.serve(Instance {
            datasets: vec![json!({"id": "x1", "name": "Only KB"})],
            ..Instance::default()
        });
        let response = get(&format!("{}/api/v1/datasets", fake.base_url()))
            .await
            .json::<serde_json::Value>()
            .await
            .expect("JSON");
        assert_eq!(
            response,
            json!({"code": 0, "data": [{"id": "x1", "name": "Only KB"}], "total": 1})
        );
        let chunks = get(&format!(
            "{}/api/v1/datasets/ds1/documents/doc1/chunks",
            fake.base_url()
        ))
        .await
        .json::<serde_json::Value>()
        .await
        .expect("JSON");
        assert_eq!(chunks["code"], 102);
    }

    #[tokio::test]
    async fn serves_documents_and_chunks() {
        let fake = FakeRagflow::start();
        let documents = get(&format!(
            "{}/api/v1/datasets/ds1/documents?page_size=100",
            fake.base_url()
        ))
        .await
        .json::<serde_json::Value>()
        .await
        .expect("JSON");
        assert_eq!(documents["code"], 0);
        assert_eq!(documents["data"]["total"], 2);
        assert_eq!(documents["data"]["docs"][0]["name"], "secret-report.pdf");

        let chunks = get(&format!(
            "{}/api/v1/datasets/ds1/documents/doc1/chunks",
            fake.base_url()
        ))
        .await
        .json::<serde_json::Value>()
        .await
        .expect("JSON");
        assert_eq!(chunks["data"]["total"], 3);
        assert_eq!(
            chunks["data"]["chunks"][0]["content_with_weight"],
            "Passage 1 — Müller café"
        );
        assert_eq!(chunks["data"]["doc"]["id"], "doc1");

        let missing = get(&format!(
            "{}/api/v1/datasets/ds9/documents",
            fake.base_url()
        ))
        .await;
        assert_eq!(missing.status(), 404);
        assert_eq!(
            missing.json::<serde_json::Value>().await.expect("JSON")["code"],
            102
        );
    }

    #[tokio::test]
    async fn serves_the_scripted_document_pages() {
        let fake = FakeRagflow::start();
        let mut instance = Instance::default();
        instance.documents.insert(
            "ds1".to_owned(),
            (0..150)
                .map(|n| json!({"id": format!("doc{n}"), "name": "One document"}))
                .collect(),
        );
        fake.serve(instance);
        let second = get(&format!(
            "{}/api/v1/datasets/ds1/documents?page=2&page_size=100",
            fake.base_url()
        ))
        .await
        .json::<serde_json::Value>()
        .await
        .expect("JSON");
        assert_eq!(second["data"]["total"], 150);
        assert_eq!(second["data"]["docs"][0]["id"], "doc100");
        assert_eq!(second["data"]["docs"].as_array().map(Vec::len), Some(50));

        let beyond = get(&format!(
            "{}/api/v1/datasets/ds1/documents?page=3&page_size=100",
            fake.base_url()
        ))
        .await
        .json::<serde_json::Value>()
        .await
        .expect("JSON");
        assert_eq!(beyond["data"]["docs"], json!([]));
        assert_eq!(beyond["data"]["total"], 150);
    }

    #[tokio::test]
    async fn records_method_path_query_and_headers() {
        let fake = FakeRagflow::start();
        get(&format!(
            "{}/api/v1/datasets?page=2&page_size=1",
            fake.base_url()
        ))
        .await;

        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, "/api/v1/datasets");
        assert_eq!(request.query.as_deref(), Some("page=2&page_size=1"));
        assert_eq!(query_param(request, "page_size"), Some("1"));
        assert_eq!(query_param(request, "missing"), None);
        assert_eq!(
            request.header("authorization"),
            Some("Bearer test-key-0123456789")
        );
        assert_eq!(
            request.header("USER-AGENT"),
            Some("RAGFlow-MCP-Server/1.0.0")
        );
        assert!(request.body.is_empty());
        assert_eq!(fake.requests_to("GET", "/api/v1/datasets").len(), 1);
        assert!(fake.requests_to("POST", "/api/v1/retrieval").is_empty());

        fake.clear_requests();
        assert!(fake.requests().is_empty());
    }

    #[tokio::test]
    async fn records_the_body_of_a_retrieval() {
        let fake = FakeRagflow::start();
        let body = json!({
            "question": "passage",
            "dataset_ids": ["ds1"],
            "top_k": 1024,
            "similarity_threshold": 0.2,
            "page": 1,
            "page_size": 2
        });
        let response = client(Duration::from_secs(10))
            .post(format!("{}/api/v1/retrieval", fake.base_url()))
            .header("Authorization", format!("Bearer {KEY}"))
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
            .expect("the fake answers")
            .json::<serde_json::Value>()
            .await
            .expect("JSON");
        assert_eq!(response["code"], 0);
        assert_eq!(response["data"]["total"], 3);
        assert_eq!(response["data"]["chunks"].as_array().map(Vec::len), Some(2));

        let request = &fake.requests()[0];
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/api/v1/retrieval");
        assert!(request.query.is_none());
        assert_eq!(request.header("content-type"), Some("application/json"));
        assert_eq!(request.body_json(), Some(body));
    }

    #[tokio::test]
    async fn filters_retrieval_by_document_and_slices_it_by_page() {
        let fake = FakeRagflow::start();
        for (page, size, expected) in [(3, 1, "c3"), (1, 2, "c1")] {
            let response = client(Duration::from_secs(10))
                .post(format!("{}/api/v1/retrieval", fake.base_url()))
                .json(
                    &json!({"question": "passage", "dataset_ids": ["ds1", "ds2"],
                              "document_ids": ["doc1"], "page": page, "page_size": size}),
                )
                .send()
                .await
                .expect("the fake answers")
                .json::<serde_json::Value>()
                .await
                .expect("JSON");
            assert_eq!(response["data"]["chunks"][0]["id"], expected, "page {page}");
            assert_eq!(response["data"]["total"], 3, "page {page}");
        }
    }

    #[tokio::test]
    async fn answers_a_failed_rerank_with_its_code_and_message() {
        let fake = FakeRagflow::start();
        fake.send_code(
            "POST",
            "/api/v1/retrieval",
            100,
            "UnsupportedProtocol(\"Request URL is missing an 'http://' or 'https://' protocol.\")",
        );
        let response = client(Duration::from_secs(10))
            .post(format!("{}/api/v1/retrieval", fake.base_url()))
            .json(&json!({"question": "passage", "dataset_ids": ["ds1"], "rerank_id": "rerank-multilingual-v3.0"}))
            .send()
            .await
            .expect("the fake answers");
        assert_eq!(response.status(), 200);
        let body = response.json::<serde_json::Value>().await.expect("JSON");
        assert_eq!(body["code"], 100);
        assert_eq!(
            body["message"],
            "UnsupportedProtocol(\"Request URL is missing an 'http://' or 'https://' protocol.\")"
        );
        assert_eq!(
            fake.requests()[0].body_json().expect("JSON")["rerank_id"],
            "rerank-multilingual-v3.0"
        );
    }

    #[tokio::test]
    async fn switches_the_answer_of_a_route() {
        let fake = FakeRagflow::start();
        fake.fail_with_status("GET", "/api/v1/datasets", 503);
        let unavailable = get(&format!("{}/api/v1/datasets", fake.base_url())).await;
        assert_eq!(unavailable.status(), 503);
        assert_eq!(
            unavailable.status().canonical_reason(),
            Some("Service Unavailable")
        );

        fake.send_invalid_body("GET", "/api/v1/datasets");
        let invalid = get(&format!("{}/api/v1/datasets", fake.base_url())).await;
        assert_eq!(invalid.status(), 200);
        let text = invalid.text().await.expect("body");
        assert_eq!(text, "<html>upstream unavailable</html>");
        assert!(serde_json::from_str::<serde_json::Value>(&text).is_err());

        fake.send_code("GET", "/api/v1/datasets", 100, "Dataset service is down");
        let body = get(&format!("{}/api/v1/datasets", fake.base_url()))
            .await
            .json::<serde_json::Value>()
            .await
            .expect("JSON");
        assert_eq!(
            body,
            json!({"code": 100, "message": "Dataset service is down"})
        );
    }

    #[tokio::test]
    async fn answers_with_the_scripted_bodies_in_order() {
        let fake = FakeRagflow::start();
        let first = json!({"code": 0, "data": [1], "total": 2});
        let last = json!({"code": 0, "data": [2], "total": 2});
        fake.script("GET", "/api/v1/datasets", &[first.clone(), last.clone()]);

        let mut bodies = Vec::new();
        for _ in 0..3 {
            bodies.push(
                get(&format!("{}/api/v1/datasets", fake.base_url()))
                    .await
                    .json::<serde_json::Value>()
                    .await
                    .expect("JSON"),
            );
        }

        assert_eq!(bodies, [first, last.clone(), last]);
        assert_eq!(fake.requests_to("GET", "/api/v1/datasets").len(), 3);
    }

    #[tokio::test]
    async fn closes_the_connection_when_told_to() {
        let fake = FakeRagflow::start();
        fake.close_connection_on("GET", "/api/v1/datasets");
        let result = client(Duration::from_secs(10))
            .get(format!("{}/api/v1/datasets", fake.base_url()))
            .send()
            .await;
        assert!(result.is_err(), "a closed connection gives no response");
        assert_eq!(
            fake.requests().len(),
            1,
            "the request is recorded all the same"
        );
    }

    #[tokio::test]
    async fn hangs_until_the_fake_is_dropped() {
        let fake = FakeRagflow::start();
        let address: SocketAddr = fake
            .base_url()
            .trim_start_matches("http://")
            .parse()
            .expect("address");
        fake.hang_on("GET", "/api/v1/datasets");
        let result = client(Duration::from_millis(500))
            .get(format!("{}/api/v1/datasets", fake.base_url()))
            .send()
            .await;
        assert!(
            result
                .expect_err("a hang gives no answer in time")
                .is_timeout()
        );

        drop(fake);
        assert!(
            TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err(),
            "dropping the fake stops the server"
        );
    }

    #[tokio::test]
    async fn checks_the_bearer_when_asked_to() {
        let fake = FakeRagflow::start();
        fake.require_bearer("secret");
        let refused = client(Duration::from_secs(10))
            .get(format!("{}/api/v1/datasets", fake.base_url()))
            .header("Authorization", "Bearer wrong")
            .send()
            .await
            .expect("the fake answers");
        assert_eq!(refused.status(), 401);
        assert_eq!(
            refused.json::<serde_json::Value>().await.expect("JSON")["code"],
            401
        );

        let allowed = get(&format!("{}/api/v1/datasets", fake.base_url())).await;
        assert_eq!(
            allowed.status(),
            401,
            "the demo key is not the expected one"
        );
        fake.require_bearer("test-key-0123456789");
        assert_eq!(
            get(&format!("{}/api/v1/datasets", fake.base_url()))
                .await
                .status(),
            200
        );
    }

    #[tokio::test]
    async fn a_server_without_routes_answers_404() {
        let http = FakeHttp::start();
        assert!(http.base_url().starts_with("http://127.0.0.1:"));
        let response = get(&format!("{}/api/v1/datasets", http.base_url())).await;
        assert_eq!(response.status(), 404);
        assert_eq!(
            response.json::<serde_json::Value>().await.expect("JSON"),
            json!({"error": "no route"})
        );
        assert_eq!(http.requests()[0].path, "/api/v1/datasets");
        http.clear_requests();
        assert!(http.requests().is_empty());
    }
}
