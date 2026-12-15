//! Fake provider of chat completions for the integration tests.
//!
//! It answers the chat completion endpoint of the OpenAI API, which OpenRouter serves as well,
//! with a message whose content a test scripts. Every request is recorded. The fake can answer
//! with an error status, close the connection, or hang.
//!
//! Other integration tests include this file as a module:
//!
//! ```ignore
//! #[path = "fake_provider.rs"]
//! mod fake_provider;
//! ```

// A test binary that includes both fakes loads the shared module twice, once per fake;
// each copy is the server of its fake.
#[allow(clippy::duplicate_mod)]
#[path = "common/mod.rs"]
pub mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde_json::json;

use common::{FakeHttp, RecordedRequest, Reply};

/// One step of what the fake answers to the requests: the steps of a script are handed out
/// one after the other.
#[derive(Clone, Debug)]
pub enum Step {
    /// A finished message whose content is that text.
    Content(String),
    /// Another reply: an error status, a closed connection or a hang.
    Failure(Reply),
}

/// A fake provider on an ephemeral port of localhost.
pub struct FakeProvider {
    http: FakeHttp,
    /// The steps the requests get, in their order; an empty script answers `{}`.
    script: Arc<Mutex<VecDeque<Step>>>,
}

impl FakeProvider {
    /// Starts a fake whose messages are empty JSON objects.
    pub fn start() -> Self {
        let http = FakeHttp::start();
        let script = Arc::new(Mutex::new(VecDeque::new()));
        let scripted = Arc::clone(&script);
        http.fallback(move |request| complete(request, &scripted));
        Self { http, script }
    }

    /// The base URL of the API, `http://127.0.0.1:{port}/v1`, without a trailing slash.
    pub fn base_url(&self) -> String {
        format!("{}/v1", self.http.base_url())
    }

    /// Makes every message carry that content from now on.
    pub fn set_answer(&self, content: &str) {
        self.set_answers(&[content]);
    }

    /// Makes the messages carry these contents, in the order of the requests; once the
    /// list is used up, the last one again.
    pub fn set_answers(&self, contents: &[&str]) {
        self.script(
            contents
                .iter()
                .map(|content| Step::Content((*content).to_owned()))
                .collect(),
        );
    }

    /// Answers the requests with these steps, in their order; once the list is used up,
    /// the last one again.
    pub fn script(&self, steps: Vec<Step>) {
        *self.script.lock().expect("script poisoned") = steps.into();
    }

    /// Answers with that status and body from now on.
    pub fn fail_with(&self, status: u16, body: &str) {
        self.script(vec![Step::Failure(Reply::text(status, body))]);
    }

    /// Closes the connection of every request without answering, from now on.
    pub fn close_connection(&self) {
        self.script(vec![Step::Failure(Reply::close_connection())]);
    }

    /// Lets every request wait without an answer, from now on.
    pub fn hang(&self) {
        self.script(vec![Step::Failure(Reply::hang())]);
    }

    /// Every recorded request, oldest first.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.http.requests()
    }

    /// Forgets every recorded request.
    pub fn clear_requests(&self) {
        self.http.clear_requests();
    }
}

fn complete(request: &RecordedRequest, script: &Mutex<VecDeque<Step>>) -> Reply {
    let step = {
        let mut script = script.lock().expect("script poisoned");
        match script.len() {
            0 => Step::Content("{}".to_owned()),
            1 => script[0].clone(),
            _ => script.pop_front().expect("a step"),
        }
    };
    let content = match step {
        Step::Content(content) => content,
        Step::Failure(reply) => return reply,
    };
    let body = request.body_json().unwrap_or_else(|| json!({}));
    Reply::json(
        200,
        &json!({
            "id": "chatcmpl-fake",
            "object": "chat.completion",
            "created": 1_733_961_600_u64,
            "model": body["model"],
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": content},
                "logprobs": null,
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 20, "total_tokens": 30}
        }),
    )
}

#[cfg(test)]
mod tests {
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;

    use serde_json::json;

    use super::FakeProvider;
    use super::Step;
    use super::common::Reply;

    const KEY: &str = "sk-test-0123456789";

    fn client(timeout: Duration) -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(timeout)
            .build()
            .expect("HTTP client")
    }

    fn completion(base_url: &str) -> reqwest::RequestBuilder {
        client(Duration::from_secs(10))
            .post(format!("{base_url}/chat/completions"))
            .header("Authorization", format!("Bearer {KEY}"))
            .json(&json!({"model": "openai/gpt-4o-mini", "messages": [{"role": "user", "content": "Analyse"}]}))
    }

    async fn content(base_url: &str) -> String {
        let response = completion(base_url).send().await.expect("the fake answers");
        assert_eq!(response.status(), 200);
        let body = response.json::<serde_json::Value>().await.expect("JSON");
        assert_eq!(body["object"], "chat.completion");
        assert_eq!(body["choices"][0]["finish_reason"], "stop");
        body["choices"][0]["message"]["content"]
            .as_str()
            .expect("the content is text")
            .to_owned()
    }

    #[tokio::test]
    async fn answers_with_the_scripted_content() {
        let fake = FakeProvider::start();
        assert_eq!(content(&fake.base_url()).await, "{}");
        fake.set_answer("  {\"refinement_needed\": false}  ");
        assert_eq!(
            content(&fake.base_url()).await,
            "  {\"refinement_needed\": false}  "
        );
    }

    #[tokio::test]
    async fn answers_in_the_order_of_the_script_and_the_last_one_again() {
        let fake = FakeProvider::start();
        fake.set_answers(&["first", "second"]);
        assert_eq!(content(&fake.base_url()).await, "first");
        assert_eq!(content(&fake.base_url()).await, "second");
        assert_eq!(content(&fake.base_url()).await, "second");

        fake.script(vec![
            Step::Content("third".to_owned()),
            Step::Failure(Reply::close_connection()),
        ]);
        assert_eq!(content(&fake.base_url()).await, "third");
        assert!(completion(&fake.base_url()).send().await.is_err());
        assert!(completion(&fake.base_url()).send().await.is_err());
        assert_eq!(fake.requests().len(), 6);
    }

    #[tokio::test]
    async fn records_the_path_the_bearer_and_the_model() {
        let fake = FakeProvider::start();
        content(&fake.base_url()).await;

        let request = &fake.requests()[0];
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/v1/chat/completions");
        assert!(request.query.is_none());
        assert_eq!(
            request.header("Authorization"),
            Some("Bearer sk-test-0123456789")
        );
        assert_eq!(request.header("HTTP-Referer"), None);
        assert_eq!(
            request.body_json().expect("JSON")["model"],
            "openai/gpt-4o-mini"
        );
        assert!(
            request
                .headers
                .iter()
                .any(|(name, _)| name == "content-type")
        );

        fake.clear_requests();
        assert!(fake.requests().is_empty());
    }

    #[tokio::test]
    async fn serves_the_endpoint_without_the_version_prefix_too() {
        let fake = FakeProvider::start();
        let base = fake.base_url().trim_end_matches("/v1").to_owned();
        assert_eq!(content(&base).await, "{}");
        assert_eq!(fake.requests()[0].path, "/chat/completions");
    }

    #[tokio::test]
    async fn fails_with_the_scripted_status_and_body() {
        let fake = FakeProvider::start();
        fake.fail_with(401, "{\"error\": {\"message\": \"No auth credentials found\", \"type\": \"invalid_request_error\"}}");
        let response = completion(&fake.base_url())
            .send()
            .await
            .expect("the fake answers");
        assert_eq!(response.status(), 401);
        assert_eq!(
            response.json::<serde_json::Value>().await.expect("JSON")["error"]["type"],
            "invalid_request_error"
        );
    }

    #[tokio::test]
    async fn closes_the_connection_when_told_to() {
        let fake = FakeProvider::start();
        fake.close_connection();
        assert!(completion(&fake.base_url()).send().await.is_err());
        assert_eq!(fake.requests().len(), 1);
    }

    #[tokio::test]
    async fn hangs_until_the_fake_is_dropped() {
        let fake = FakeProvider::start();
        let address: SocketAddr = fake
            .base_url()
            .trim_start_matches("http://")
            .trim_end_matches("/v1")
            .parse()
            .expect("address");
        fake.hang();
        let result = client(Duration::from_millis(500))
            .post(format!("{}/chat/completions", fake.base_url()))
            .json(&json!({"model": "m"}))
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
    async fn a_route_replaces_the_scripted_answer() {
        let fake = FakeProvider::start();
        assert!(
            fake.base_url().starts_with("http://127.0.0.1:") && fake.base_url().ends_with("/v1")
        );
        let reply = Reply::json(200, &json!({"id": "chatcmpl-route"}));
        fake.http
            .route("POST", "/v1/chat/completions", move |_| reply.clone());
        let response = completion(&fake.base_url())
            .send()
            .await
            .expect("the fake answers");
        assert_eq!(
            response.json::<serde_json::Value>().await.expect("JSON")["id"],
            "chatcmpl-route"
        );
        assert_eq!(fake.requests().len(), 1);
    }
}
