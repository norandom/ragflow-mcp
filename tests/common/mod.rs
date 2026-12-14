//! Shared pieces of the fake servers the integration tests talk to.
//!
//! A fake binds to a port of 127.0.0.1 that the operating system picks, answers each request
//! from its routes and records what it received. It handles one connection at a time, so the
//! record keeps the order in which the requests arrived. Dropping it stops the server.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::Value as Json;

/// A request as a fake received it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedRequest {
    /// The method, as sent.
    pub method: String,
    /// The path without the query string.
    pub path: String,
    /// The query string without the leading `?`; `None` when the request has none.
    pub query: Option<String>,
    /// The body, empty for a request without one.
    pub body: Vec<u8>,
    /// The headers with their names in lower case, in the order received.
    pub headers: Vec<(String, String)>,
}

impl RecordedRequest {
    /// The value of the first header with that name, whatever its case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The body parsed as JSON; `None` when it is not JSON.
    pub fn body_json(&self) -> Option<Json> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// What a fake answers to one request.
#[derive(Clone, Debug)]
pub struct Reply {
    status: u16,
    content_type: &'static str,
    behavior: Behavior,
}

#[derive(Clone, Debug)]
enum Behavior {
    Body(Vec<u8>),
    CloseConnection,
    Hang,
}

impl Reply {
    /// A response with that status and a JSON body.
    pub fn json(status: u16, body: &Json) -> Self {
        Self::with_body(
            status,
            "application/json",
            serde_json::to_vec(body).expect("JSON encodes"),
        )
    }

    /// A response with that status and a plain text body.
    pub fn text(status: u16, body: &str) -> Self {
        Self::with_body(status, "text/plain", body.as_bytes().to_vec())
    }

    fn with_body(status: u16, content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type,
            behavior: Behavior::Body(body),
        }
    }

    /// Accepts the connection and closes it without answering.
    pub fn close_connection() -> Self {
        Self {
            status: 200,
            content_type: "text/plain",
            behavior: Behavior::CloseConnection,
        }
    }

    /// Accepts the connection and never answers; the wait ends when the fake is dropped.
    pub fn hang() -> Self {
        Self {
            status: 200,
            content_type: "text/plain",
            behavior: Behavior::Hang,
        }
    }
}

type Handler = Arc<dyn Fn(&RecordedRequest) -> Reply + Send + Sync>;

#[derive(Default)]
struct Routes {
    /// Exact routes; the one added last wins.
    exact: Vec<(String, String, Handler)>,
    /// Answers every request no exact route matches.
    fallback: Option<Handler>,
}

impl Routes {
    fn find(&self, method: &str, path: &str) -> Option<&Handler> {
        self.exact
            .iter()
            .rev()
            .find(|(route_method, route_path, _)| route_method == method && route_path == path)
            .map(|(_, _, handler)| handler)
            .or(self.fallback.as_ref())
    }
}

/// A small HTTP server for tests, with routes and a record of the requests.
pub struct FakeHttp {
    address: SocketAddr,
    routes: Arc<Mutex<Routes>>,
    log: Arc<Mutex<Vec<RecordedRequest>>>,
    running: Arc<AtomicBool>,
    /// Ends a [`Reply::hang`] when the server stops.
    stop: Option<Sender<()>>,
    accept: Option<JoinHandle<()>>,
}

impl FakeHttp {
    /// Starts a server without routes; it answers 404 to everything.
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port on localhost");
        let address = listener.local_addr().expect("the port just bound");
        let routes = Arc::new(Mutex::new(Routes::default()));
        let log = Arc::new(Mutex::new(Vec::new()));
        let running = Arc::new(AtomicBool::new(true));
        let (stop, stopped) = mpsc::channel::<()>();
        let hang_until_stopped = Arc::new(Mutex::new(stopped));

        let accept = {
            // The thread gets its own handles; the server keeps the others.
            let routes = Arc::clone(&routes);
            let log = Arc::clone(&log);
            let running = Arc::clone(&running);
            thread::spawn(move || {
                for stream in listener.incoming() {
                    if !running.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut stream) = stream else { continue };
                    serve(&mut stream, &routes, &log, &hang_until_stopped);
                }
            })
        };
        Self {
            address,
            routes,
            log,
            running,
            stop: Some(stop),
            accept: Some(accept),
        }
    }

    /// `http://127.0.0.1:{port}`, without a trailing slash.
    pub fn base_url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Answers requests with that method and path with the handler's reply.
    pub fn route(
        &self,
        method: &str,
        path: &str,
        handler: impl Fn(&RecordedRequest) -> Reply + Send + Sync + 'static,
    ) {
        let mut routes = self.routes.lock().expect("routes poisoned");
        routes
            .exact
            .push((method.to_owned(), path.to_owned(), Arc::new(handler)));
    }

    /// Answers every request that no exact route matches.
    pub fn fallback(&self, handler: impl Fn(&RecordedRequest) -> Reply + Send + Sync + 'static) {
        self.routes.lock().expect("routes poisoned").fallback = Some(Arc::new(handler));
    }

    /// Every recorded request, oldest first.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.log.lock().expect("request record poisoned").clone()
    }

    /// Forgets every recorded request.
    pub fn clear_requests(&self) {
        self.log.lock().expect("request record poisoned").clear();
    }
}

impl Drop for FakeHttp {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        // Ends a hang in progress.
        drop(self.stop.take());
        // Wakes the accept loop.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_secs(5));
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
    }
}

fn serve(
    stream: &mut TcpStream,
    routes: &Mutex<Routes>,
    log: &Mutex<Vec<RecordedRequest>>,
    hang_until_stopped: &Mutex<Receiver<()>>,
) {
    let request = match read_request(stream) {
        Ok(Some(request)) => request,
        Ok(None) | Err(_) => return,
    };
    log.lock()
        .expect("request record poisoned")
        .push(request.clone());
    let reply = routes
        .lock()
        .expect("routes poisoned")
        .find(&request.method, &request.path)
        .map(|handler| handler(&request))
        .unwrap_or_else(|| Reply::json(404, &serde_json::json!({"error": "no route"})));
    match reply.behavior {
        Behavior::Body(ref body) => {
            let _ = write_response(stream, &reply, body);
        }
        Behavior::CloseConnection => {
            let _ = stream.shutdown(Shutdown::Both);
        }
        Behavior::Hang => {
            let _ = hang_until_stopped
                .lock()
                .expect("hang signal poisoned")
                .recv();
        }
    }
}

fn read_request(stream: &mut TcpStream) -> io::Result<Option<RecordedRequest>> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut request_line = line.split_whitespace();
    let method = request_line.next().unwrap_or_default().to_owned();
    let target = request_line.next().unwrap_or_default().to_owned();
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, Some(query.to_owned())),
        None => (target.as_str(), None),
    };

    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }

    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;

    Ok(Some(RecordedRequest {
        method,
        path: path.to_owned(),
        query,
        body,
        headers,
    }))
}

fn write_response(stream: &mut TcpStream, reply: &Reply, body: &[u8]) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.status,
        reason(reply.status),
        reply.content_type,
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}
