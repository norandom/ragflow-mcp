//! The RAGFlow client: the HTTP transport every call goes through, and its operations.
//!
//! [`RagflowClient`] holds the one HTTP client of the process, with the headers and the
//! timeouts of v0.2.1, and the dataset cache that a listing refreshes (criterion 5.7).
//! [`RagflowClient::request`] sends one request and returns the answer as JSON or as a
//! [`ToolError`]. The operations that build on it are in [`listing`], [`lookup`] and
//! [`retrieval`].

use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{
    AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, IntoHeaderName,
    USER_AGENT as USER_AGENT_HEADER,
};
use reqwest::{Client, Method, StatusCode};
use serde_json::Value;

use crate::cache::DatasetCache;
use crate::error::ToolError;
use crate::validation::redact;

pub mod listing;
pub mod lookup;
pub mod retrieval;

/// Time RAGFlow has to accept a connection (criterion 3.3).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Time one request may take, from sending it to the last byte of its answer (criterion 3.3).
const TOTAL_TIMEOUT: Duration = Duration::from_secs(30);
/// The user agent of every request, the one of v0.2.1 (criterion 3.2).
const USER_AGENT: &str = "RAGFlow-MCP-Server/1.0.0";
/// The header that carries the client ID of a Cloudflare Access service token.
const CF_ACCESS_CLIENT_ID: HeaderName = HeaderName::from_static("cf-access-client-id");
/// The header that carries the secret of a Cloudflare Access service token.
const CF_ACCESS_CLIENT_SECRET: HeaderName = HeaderName::from_static("cf-access-client-secret");

/// The client of one RAGFlow instance.
///
/// It holds the one HTTP client of the process, so that every request carries the same
/// headers and an open connection is used again, and the dataset cache that a listing
/// refreshes.
#[derive(Debug)]
pub struct RagflowClient {
    http: Client,
    /// The base URL of the instance without its trailing slashes.
    base_url: String,
    /// Dataset IDs by name, as the last dataset listing reported them.
    cache: Arc<DatasetCache>,
    /// The reranking model of `RAGFLOW_DEFAULT_RERANK`, which a retrieval with `use_rerank`
    /// sends as `rerank_id` (criterion 6.3); `None` when none is configured.
    default_rerank: Option<String>,
}

impl RagflowClient {
    /// Creates the client of the instance at `base_url`, called with `api_key`.
    ///
    /// `cf_access` holds the client ID and the secret of a Cloudflare Access service token,
    /// as the settings do. Its two headers are sent only while both values are non-empty
    /// (criterion 2.12). The client starts without a default reranking model;
    /// [`Self::with_default_rerank`] gives it one (criterion 6.3).
    ///
    /// # Errors
    ///
    /// [`ToolError::Api`] with `Unexpected API error: {detail}` when the HTTP client cannot
    /// be built. A key with a control character is the usual cause; v0.2.1 builds its client
    /// and lets each request fail with an error of the same kind.
    pub fn new(
        base_url: &str,
        api_key: &str,
        cf_access: Option<&(String, String)>,
    ) -> Result<Self, ToolError> {
        Self::with_timeouts(base_url, api_key, cf_access, CONNECT_TIMEOUT, TOTAL_TIMEOUT)
    }

    /// [`Self::new`] with other timeouts.
    fn with_timeouts(
        base_url: &str,
        api_key: &str,
        cf_access: Option<&(String, String)>,
        connect_timeout: Duration,
        total_timeout: Duration,
    ) -> Result<Self, ToolError> {
        let cf_access = cf_access.filter(|(id, secret)| !id.is_empty() && !secret.is_empty());
        let http = Client::builder()
            // v0.2.1 ignores the proxy settings of the machine, and its certificates are
            // checked against the trust store of the operating system. The default of
            // `reqwest` does the same for certificates (criterion 3.14).
            .no_proxy()
            // v0.2.1 speaks HTTP/1.1 only, and calls made one after the other gain nothing
            // from HTTP/2.
            .http1_only()
            .default_headers(default_headers(api_key, cf_access)?)
            .connect_timeout(connect_timeout)
            .timeout(total_timeout)
            .build()
            .map_err(unexpected_api_error)?;
        if cf_access.is_some() {
            tracing::info!("Cloudflare Zero Trust authentication enabled");
        }
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            cache: Arc::new(DatasetCache::new()),
            default_rerank: None,
        })
    }

    /// Gives the client the default reranking model of the settings, which a retrieval with
    /// `use_rerank` sends as `rerank_id` (criterion 6.3). `None` leaves a retrieval without
    /// `rerank_id`, and makes one that asks for reranking fail before a request (criterion
    /// 6.10).
    #[must_use]
    pub fn with_default_rerank(mut self, default_rerank: Option<String>) -> Self {
        self.default_rerank = default_rerank;
        self
    }

    /// Sends one request to RAGFlow and returns its answer as JSON, whatever the shape of
    /// that JSON is: what the shape means is for the operation that asked to decide.
    ///
    /// `endpoint` is the path under the base URL, `body` the JSON to send and `query` the
    /// parameters of the query string, in the order given.
    ///
    /// # Errors
    ///
    /// - [`ToolError::Api`] with `RAGFlow API error: {reason}` for a status other than 200
    ///   (criterion 3.4), where `{reason}` is the phrase the standard gives the status.
    /// - [`ToolError::Api`] with `Invalid JSON response from RAGFlow API` for an answer that
    ///   is not JSON (criterion 3.5).
    /// - [`ToolError::Connection`] with `Failed to connect to RAGFlow API: {detail}` when the
    ///   connection cannot be made, breaks or times out (criterion 3.6).
    pub async fn request(
        &self,
        method: Method,
        endpoint: &str,
        body: Option<&Value>,
        query: &[(&str, &str)],
    ) -> Result<Value, ToolError> {
        let url = format!("{}{endpoint}", self.base_url);
        let mut request = self.http.request(method, &url).query(query);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(transport_error)?;
        let status = response.status();
        // The answer is read before its status is looked at, as v0.2.1 reads it, so an
        // answer that breaks off is a connection error whatever its status.
        let body = response.bytes().await.map_err(transport_error)?;
        if status != StatusCode::OK {
            return Err(ToolError::Api(format!(
                "RAGFlow API error: {}",
                reason(status)
            )));
        }
        serde_json::from_slice(&body)
            .map_err(|_| ToolError::Api("Invalid JSON response from RAGFlow API".to_owned()))
    }

    /// The dataset cache that a listing refreshes (criterion 5.7) and a name lookup reads.
    pub fn cache(&self) -> &DatasetCache {
        self.cache.as_ref()
    }
}

/// The headers of every request to RAGFlow (criterion 3.2 and criterion 3.12).
fn default_headers(
    api_key: &str,
    cf_access: Option<&(String, String)>,
) -> Result<HeaderMap, ToolError> {
    let mut headers = HeaderMap::new();
    set_header(&mut headers, AUTHORIZATION, format!("Bearer {api_key}"))?;
    set_header(&mut headers, CONTENT_TYPE, "application/json")?;
    set_header(&mut headers, USER_AGENT_HEADER, USER_AGENT)?;
    if let Some((id, secret)) = cf_access {
        set_header(&mut headers, CF_ACCESS_CLIENT_ID, id)?;
        set_header(&mut headers, CF_ACCESS_CLIENT_SECRET, secret)?;
    }
    Ok(headers)
}

/// Puts a header into the map with its bytes as they are. A key with a character outside
/// ASCII goes out in UTF-8, as v0.2.1 sends it; a control character cannot be sent.
fn set_header<K, V>(headers: &mut HeaderMap, name: K, value: V) -> Result<(), ToolError>
where
    K: IntoHeaderName,
    V: AsRef<[u8]>,
{
    let value = HeaderValue::from_bytes(value.as_ref()).map_err(unexpected_api_error)?;
    headers.insert(name, value);
    Ok(())
}

/// The phrase of a status: the one the standard gives it, else its number. v0.2.1 repeats
/// the phrase the server sent, which the HTTP library here does not pass on.
fn reason(status: StatusCode) -> String {
    status
        .canonical_reason()
        .map_or_else(|| status.as_u16().to_string(), str::to_owned)
}

/// Turns an error of the HTTP library into the error v0.2.1 raises for it.
fn transport_error(error: reqwest::Error) -> ToolError {
    // The URL stays out of the text: it holds whatever the user wrote into it.
    let error = error.without_url();
    let detail = error_detail(&error);
    if error.is_builder() {
        tracing::error!("Unexpected error in API request: {}", redact(&detail));
        ToolError::Api(format!("Unexpected API error: {detail}"))
    } else {
        tracing::error!("Connection error to RAGFlow API: {}", redact(&detail));
        ToolError::Connection(format!("Failed to connect to RAGFlow API: {detail}"))
    }
}

/// What went wrong, with the errors behind it: the text of the error and of each error it
/// wraps, joined by colons.
fn error_detail(error: &reqwest::Error) -> String {
    use std::error::Error as _;

    let mut detail = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        detail.push_str(": ");
        detail.push_str(&error.to_string());
        cause = error.source();
    }
    detail
}

/// The API error of v0.2.1 for what it did not expect.
fn unexpected_api_error(error: impl std::fmt::Display) -> ToolError {
    ToolError::Api(format!("Unexpected API error: {error}"))
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::{self, JoinHandle};

    use super::*;

    const KEY: &str = "test-key-0123456789";
    const DATASETS: &str = "/api/v1/datasets";

    /// A server on an ephemeral port that accepts every connection and never answers. It
    /// stops when dropped.
    struct HangingServer {
        base_url: String,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl HangingServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("a port of the loopback");
            listener.set_nonblocking(true).expect("non-blocking");
            let base_url = format!("http://{}", listener.local_addr().expect("the address"));
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = Arc::clone(&stop);
            let thread = thread::spawn(move || {
                // The streams are held so that the connections stay open.
                let mut held = Vec::new();
                while !stopped.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => held.push(stream),
                        Err(ref error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
                drop(held);
            });
            Self {
                base_url,
                stop,
                thread: Some(thread),
            }
        }
    }

    impl Drop for HangingServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    #[test]
    fn timeouts_are_those_of_v0_2_1() {
        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(10));
        assert_eq!(TOTAL_TIMEOUT, Duration::from_secs(30));
    }

    #[test]
    fn reason_is_the_standard_phrase_or_else_the_number() {
        let cases = [
            (StatusCode::OK, "OK"),
            (StatusCode::UNAUTHORIZED, "Unauthorized"),
            (StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable"),
            (StatusCode::from_u16(520).expect("a status"), "520"),
        ];
        for (status, text) in cases {
            assert_eq!(reason(status), text);
        }
    }

    #[test]
    fn a_key_with_a_control_character_cannot_be_sent() {
        let error = RagflowClient::new("http://127.0.0.1:1", "bad\nkey-0123456789", None)
            .expect_err("a control character is refused");
        assert!(
            error
                .tool_text()
                .starts_with("API Error: Unexpected API error: "),
            "{error}"
        );
        let key = "caf\u{e9}-key-0123456789";
        assert!(
            RagflowClient::new("http://127.0.0.1:1", key, None).is_ok(),
            "a character outside ASCII goes out in UTF-8"
        );
    }

    #[tokio::test]
    async fn a_request_beyond_the_total_timeout_is_a_connection_error() {
        let server = HangingServer::start();
        let client = RagflowClient::with_timeouts(
            &server.base_url,
            KEY,
            None,
            Duration::from_secs(10),
            Duration::from_millis(300),
        )
        .expect("the client is built");

        let started = std::time::Instant::now();
        let error = client
            .request(Method::GET, DATASETS, None, &[])
            .await
            .expect_err("nothing answers");

        assert!(
            matches!(
                &error,
                ToolError::Connection(detail)
                    if detail.starts_with("Failed to connect to RAGFlow API: ")
                        && detail.contains("timed out")
            ),
            "{error}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the timeout did not end the request"
        );
    }
}
