//! The HTTP transport of the RAGFlow client against the fake (task 2.1).

#[path = "fake_ragflow.rs"]
mod fake_ragflow;

use std::net::TcpListener;
use std::process::Command;

use reqwest::Method;
use serde_json::{Value, json};

use fake_ragflow::FakeRagflow;
use ragflow_claude_mcp::error::ToolError;
use ragflow_claude_mcp::ragflow::RagflowClient;

/// A made-up key that is long enough for the configuration.
const KEY: &str = "test-key-0123456789";
/// `KEY` with a character outside ASCII.
const KEY_OUTSIDE_ASCII: &str = "caf\u{e9}-key-0123456789";
const DATASETS: &str = "/api/v1/datasets";
const RETRIEVAL: &str = "/api/v1/retrieval";
/// Marks the run of [`ignores_proxy_variables`] in the child process.
const CHILD_RUN: &str = "RAGFLOW_TRANSPORT_TEST_CHILD_RUN";

/// A client for the base URL, called with [`KEY`].
fn client(base_url: &str, cf_access: Option<&(String, String)>) -> RagflowClient {
    RagflowClient::new(base_url, KEY, cf_access).expect("the client is built")
}

/// One GET request without a query string.
async fn get(client: &RagflowClient, endpoint: &str) -> Result<Value, ToolError> {
    client.request(Method::GET, endpoint, None, &[]).await
}

/// An address of the loopback whose port nothing listens on: a port the system picked is
/// bound and let go of.
fn closed_address() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port of the loopback");
    listener.local_addr().expect("the address").to_string()
}

#[tokio::test]
async fn sends_authorization_content_type_and_user_agent_on_every_request() {
    let fake = FakeRagflow::start();
    fake.require_bearer(KEY);
    let client = client(&fake.base_url(), None);

    let datasets = get(&client, DATASETS).await.expect("the fake answers");
    let documents = get(&client, "/api/v1/datasets/ds1/documents")
        .await
        .expect("the fake answers");

    assert_eq!(datasets["code"], 0);
    assert_eq!(documents["code"], 0);
    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert_eq!(request.method, "GET");
        assert_eq!(
            request.header("authorization"),
            Some(format!("Bearer {KEY}").as_str())
        );
        assert_eq!(request.header("content-type"), Some("application/json"));
        assert_eq!(
            request.header("user-agent"),
            Some("RAGFlow-MCP-Server/1.0.0")
        );
    }
}

#[tokio::test]
async fn sends_a_key_with_a_character_outside_ascii_in_utf8() {
    let fake = FakeRagflow::start();
    fake.require_bearer(KEY_OUTSIDE_ASCII);
    let client =
        RagflowClient::new(&fake.base_url(), KEY_OUTSIDE_ASCII, None).expect("the client is built");

    get(&client, DATASETS)
        .await
        .expect("the fake accepts the key");

    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].header("authorization"),
        Some(format!("Bearer {KEY_OUTSIDE_ASCII}").as_str())
    );
}

#[tokio::test]
async fn builds_the_url_from_the_base_url_and_the_query() {
    let fake = FakeRagflow::start();
    // Every trailing slash comes off the base URL, as in v0.2.1.
    let base_url = format!("{}//", fake.base_url());
    let client = client(&base_url, None);

    let answer = client
        .request(
            Method::GET,
            DATASETS,
            None,
            &[("page", "2"), ("page_size", "100")],
        )
        .await
        .expect("the fake answers");

    assert_eq!(answer["code"], 0);
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, DATASETS);
    assert_eq!(requests[0].query.as_deref(), Some("page=2&page_size=100"));
}

#[tokio::test]
async fn sends_a_json_body() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url(), None);
    let body = json!({"question": "What is a chunk?", "dataset_ids": ["ds1"]});

    let answer = client
        .request(Method::POST, RETRIEVAL, Some(&body), &[])
        .await
        .expect("the fake answers");

    assert_eq!(answer["code"], 0);
    assert_eq!(answer["data"]["total"], 3);
    let requests = fake.requests_to("POST", RETRIEVAL);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].body_json(), Some(body));
    assert_eq!(
        requests[0]
            .headers
            .iter()
            .filter(|(name, _)| name == "content-type")
            .count(),
        1,
        "the body and the default headers do not repeat the type"
    );
    assert_eq!(requests[0].header("content-type"), Some("application/json"));
}

#[tokio::test]
async fn sends_the_cloudflare_headers_only_while_both_values_are_set() {
    let fake = FakeRagflow::start();
    let tokens = [
        Some(("client-id".to_owned(), "client-secret".to_owned())),
        Some(("client-id".to_owned(), String::new())),
        Some((String::new(), "client-secret".to_owned())),
        None,
    ];
    for cf_access in &tokens {
        let client = client(&fake.base_url(), cf_access.as_ref());
        get(&client, DATASETS)
            .await
            .expect("the Cloudflare headers do not decide the answer");
    }

    let requests = fake.requests();
    assert_eq!(requests.len(), tokens.len());
    assert_eq!(requests[0].header("cf-access-client-id"), Some("client-id"));
    assert_eq!(
        requests[0].header("cf-access-client-secret"),
        Some("client-secret")
    );
    for request in &requests[1..] {
        assert_eq!(request.header("cf-access-client-id"), None);
        assert_eq!(request.header("cf-access-client-secret"), None);
    }
}

#[tokio::test]
async fn reports_a_status_other_than_200_with_its_reason() {
    let fake = FakeRagflow::start();
    fake.require_bearer("another-key-0123456789");
    let client = client(&fake.base_url(), None);

    let error = get(&client, DATASETS)
        .await
        .expect_err("the fake refuses the key");
    assert_eq!(
        error,
        ToolError::Api("RAGFlow API error: Unauthorized".to_owned())
    );
    assert_eq!(
        error.tool_text(),
        "API Error: RAGFlow API error: Unauthorized"
    );

    for (status, reason) in [(403, "Forbidden"), (503, "Service Unavailable")] {
        fake.fail_with_status("GET", DATASETS, status);
        let error = get(&client, DATASETS)
            .await
            .expect_err("a status other than 200 is an error");
        assert_eq!(
            error,
            ToolError::Api(format!("RAGFlow API error: {reason}"))
        );
    }
}

#[tokio::test]
async fn reports_an_answer_that_is_not_json() {
    let fake = FakeRagflow::start();
    fake.send_invalid_body("GET", DATASETS);
    let client = client(&fake.base_url(), None);

    let error = get(&client, DATASETS)
        .await
        .expect_err("a body that is not JSON is an error");

    assert_eq!(
        error,
        ToolError::Api("Invalid JSON response from RAGFlow API".to_owned())
    );
}

#[tokio::test]
async fn reports_a_closed_port_as_a_connection_error() {
    let client = client(&format!("http://{}", closed_address()), None);

    let error = get(&client, DATASETS)
        .await
        .expect_err("nothing listens on the port");

    assert!(
        matches!(
            &error,
            ToolError::Connection(detail)
                if detail.starts_with("Failed to connect to RAGFlow API: ")
        ),
        "{error}"
    );
    assert!(
        error
            .tool_text()
            .starts_with("API Error: Failed to connect to RAGFlow API: ")
    );
}

#[tokio::test]
async fn reports_a_closed_connection_as_a_connection_error() {
    let fake = FakeRagflow::start();
    fake.close_connection_on("GET", DATASETS);
    let client = client(&fake.base_url(), None);

    let error = get(&client, DATASETS)
        .await
        .expect_err("the connection closes without an answer");

    assert!(
        matches!(
            &error,
            ToolError::Connection(detail)
                if detail.starts_with("Failed to connect to RAGFlow API: ")
        ),
        "{error}"
    );
}

/// v0.2.1 ignores the proxy settings of the machine, and so does the client (criterion 3.14).
///
/// The variables belong to the whole process and are read when an HTTP client is built, so
/// this test runs itself again in a child process that has them set.
#[tokio::test]
async fn ignores_proxy_variables() {
    if std::env::var_os(CHILD_RUN).is_some() {
        run_with_a_proxy_variable_set().await;
        return;
    }

    let proxy = FakeRagflow::start();
    let output = Command::new(std::env::current_exe().expect("the test binary"))
        .args(["--exact", "ignores_proxy_variables", "--nocapture"])
        .env(CHILD_RUN, "1")
        .env("HTTP_PROXY", proxy.base_url())
        // Nothing may take the loopback off the proxy: a bypass list of the system, another
        // variable, or the CGI rule that ignores an upper-case variable.
        .env("NO_PROXY", "nothing.invalid")
        .env_remove("no_proxy")
        .env_remove("ALL_PROXY")
        .env_remove("all_proxy")
        .env_remove("HTTPS_PROXY")
        .env_remove("https_proxy")
        .env_remove("REQUEST_METHOD")
        .output()
        .expect("the test binary runs again");
    assert!(
        output.status.success(),
        "the child run failed\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    // The request of the control went to the proxy, and no other request did.
    let requests = proxy.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(
        (requests[0].method == "GET"
            && requests[0].path.starts_with("http://127.0.0.1:")
            && requests[0].path.ends_with(DATASETS))
    );
}

/// The assertions of [`ignores_proxy_variables`] for the process that has `HTTP_PROXY` set.
async fn run_with_a_proxy_variable_set() {
    let fake = FakeRagflow::start();

    // The control: an HTTP client with the proxy settings of the process sends its request
    // to the proxy, which has no route for it and answers 404.
    let control = reqwest::Client::new()
        .get(format!("{}{DATASETS}", fake.base_url()))
        .send()
        .await
        .expect("the proxy answers");
    assert_eq!(control.status(), 404);
    assert!(
        fake.requests().is_empty(),
        "the control reached the fake directly"
    );

    // The client ignores the proxy, so the fake answers.
    let answer = get(&client(&fake.base_url(), None), DATASETS)
        .await
        .expect("the fake answers directly");
    assert_eq!(answer["code"], 0);
    assert_eq!(fake.requests().len(), 1);
}
