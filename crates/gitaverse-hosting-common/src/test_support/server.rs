//! A loopback HTTP/1.1 server for integration tests.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

/// Largest request head (request line and headers) the server reads.
const MAX_HEAD_BYTES: usize = 64 * 1024;
/// Largest request body the server reads.
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
/// A connection that sends nothing for this long is dropped.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// A request as the server received it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecordedRequest {
    /// Method token (`GET`).
    pub method: String,
    /// Request target: path and query (`/repos/o/r?page=2`).
    pub target: String,
    /// Header names in lower case; repeated headers joined with `, ` (as Node's
    /// `IncomingMessage.headers`).
    pub headers: BTreeMap<String, String>,
    /// Request body (chunked bodies decoded).
    pub body: Vec<u8>,
}

impl RecordedRequest {
    /// The path of [`target`](Self::target), without the query.
    pub fn path(&self) -> &str {
        self.target.split_once('?').map_or(&self.target, |(p, _)| p)
    }

    /// The query of [`target`](Self::target), without `?`.
    pub fn query(&self) -> Option<&str> {
        self.target.split_once('?').map(|(_, q)| q)
    }

    /// A header by its name in any case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// The body as (lossy) UTF-8 text.
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// A response to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopbackResponse {
    /// Status code.
    pub status: u16,
    /// Headers, in order; `content-length` and `connection` are added by the server.
    pub headers: Vec<(String, String)>,
    /// Body (not sent for `HEAD`, 204 and 304).
    pub body: Vec<u8>,
}

impl LoopbackResponse {
    /// An empty response with `status`.
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// Adds a header (repeat the call for a repeated header).
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Sets the body.
    #[must_use]
    pub fn body(mut self, body: impl AsRef<[u8]>) -> Self {
        self.body = body.as_ref().to_vec();
        self
    }

    /// Sets a JSON body and `content-type: application/json`.
    #[must_use]
    pub fn json(self, value: &serde_json::Value) -> Self {
        self.header("content-type", "application/json")
            .body(value.to_string())
    }
}

/// What the handler does with a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// Sends the response and closes the connection.
    Respond(LoopbackResponse),
    /// Never answers: the connection stays open until the server is dropped (deadline tests).
    Hang,
    /// Closes the connection without answering (network-failure tests).
    Close,
}

impl From<LoopbackResponse> for Reply {
    fn from(response: LoopbackResponse) -> Self {
        Self::Respond(response)
    }
}

type Handler = dyn Fn(&RecordedRequest) -> Reply + Send + Sync;

struct Shared {
    handler: Box<Handler>,
    requests: Mutex<Vec<RecordedRequest>>,
    /// A handle on every accepted connection, so `Drop` can unblock their threads.
    open: Mutex<Vec<TcpStream>>,
    /// Connections answered with [`Reply::Hang`], kept open until the server is dropped.
    hung: Mutex<Vec<TcpStream>>,
    connections: Mutex<Vec<JoinHandle<()>>>,
    stop: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An HTTP/1.1 server on an ephemeral `127.0.0.1` port. One thread accepts, one thread serves
/// each connection, and every response closes its connection. Dropping the server stops it,
/// closes hung connections and joins its threads.
pub struct LoopbackServer {
    addr: SocketAddr,
    base_url: String,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for LoopbackServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoopbackServer")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl LoopbackServer {
    /// Starts a server answering every request with `handler`.
    ///
    /// # Errors
    ///
    /// The I/O error of binding or of starting the accept thread.
    pub fn start(
        handler: impl Fn(&RecordedRequest) -> Reply + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(Shared {
            handler: Box::new(handler),
            requests: Mutex::new(Vec::new()),
            open: Mutex::new(Vec::new()),
            hung: Mutex::new(Vec::new()),
            connections: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
        });
        let accept_shared = Arc::clone(&shared);
        let accept = std::thread::Builder::new()
            .name("loopback-accept".into())
            .spawn(move || accept_loop(&listener, &accept_shared))?;
        Ok(Self {
            addr,
            base_url: format!("http://{addr}"),
            shared,
            accept: Some(accept),
        })
    }

    /// `http://127.0.0.1:<port>`.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// [`base_url`](Self::base_url) followed by `path` (which starts with `/`).
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    /// `127.0.0.1:<port>` (what a CONNECT proxy sees as its target).
    pub fn host(&self) -> String {
        self.addr.to_string()
    }

    /// The requests received so far, in arrival order.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        lock(&self.shared.requests).clone()
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop; it sees `stop` and returns.
        drop(TcpStream::connect(self.addr));
        if let Some(accept) = self.accept.take() {
            drop(accept.join());
        }
        for stream in lock(&self.shared.open).drain(..) {
            drop(stream.shutdown(Shutdown::Both));
        }
        lock(&self.shared.hung).clear();
        let connections: Vec<_> = lock(&self.shared.connections).drain(..).collect();
        for connection in connections {
            drop(connection.join());
        }
    }
}

fn accept_loop(listener: &TcpListener, shared: &Arc<Shared>) {
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else { continue };
        if let Ok(handle) = stream.try_clone() {
            lock(&shared.open).push(handle);
        }
        let conn_shared = Arc::clone(shared);
        let spawned = std::thread::Builder::new()
            .name("loopback-conn".into())
            .spawn(move || serve(stream, &conn_shared));
        if let Ok(handle) = spawned {
            lock(&shared.connections).push(handle);
        }
    }
}

fn serve(stream: TcpStream, shared: &Shared) {
    drop(stream.set_read_timeout(Some(READ_TIMEOUT)));
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_half);
    let Ok(Some(request)) = read_request(&mut reader) else {
        return;
    };
    lock(&shared.requests).push(request.clone());
    match (shared.handler)(&request) {
        Reply::Respond(response) => {
            let mut stream = stream;
            drop(write_response(&mut stream, &request.method, &response));
            drop(stream.shutdown(Shutdown::Write));
        }
        Reply::Hang => lock(&shared.hung).push(stream),
        Reply::Close => drop(stream.shutdown(Shutdown::Both)),
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

/// Reads one request; `None` when the peer closed before sending one.
fn read_request(reader: &mut impl BufRead) -> io::Result<Option<RecordedRequest>> {
    let mut head_bytes = 0;
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    head_bytes += line.len();
    let mut parts = line.trim_end().splitn(3, ' ');
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Err(invalid("bad request line"));
    };
    let mut request = RecordedRequest {
        method: method.to_owned(),
        target: target.to_owned(),
        ..RecordedRequest::default()
    };
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(invalid("truncated head"));
        }
        head_bytes += line.len();
        if head_bytes > MAX_HEAD_BYTES {
            return Err(invalid("head too large"));
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            return Err(invalid("bad header"));
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        request
            .headers
            .entry(name)
            .and_modify(|v| {
                v.push_str(", ");
                v.push_str(value);
            })
            .or_insert_with(|| value.to_owned());
    }
    let chunked = request
        .header("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    request.body = if chunked {
        read_chunked(reader)?
    } else {
        let length = request
            .header("content-length")
            .map_or(Ok(0), |v| v.trim().parse::<usize>())
            .map_err(|_| invalid("bad content-length"))?;
        if length > MAX_BODY_BYTES {
            return Err(invalid("body too large"));
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        body
    };
    Ok(Some(request))
}

fn read_chunked(reader: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        let size_text = line.trim().split(';').next().unwrap_or_default();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| invalid("bad chunk size"))?;
        if body.len() + size > MAX_BODY_BYTES {
            return Err(invalid("body too large"));
        }
        if size == 0 {
            // Trailers end with an empty line.
            loop {
                line.clear();
                if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
                    return Ok(body);
                }
            }
        }
        let start = body.len();
        body.resize(start + size, 0);
        reader.read_exact(body.get_mut(start..).unwrap_or_default())?;
        line.clear();
        reader.read_line(&mut line)?;
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        412 => "Precondition Failed",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}

fn write_response(
    stream: &mut impl Write,
    method: &str,
    response: &LoopbackResponse,
) -> io::Result<()> {
    let no_body = method.eq_ignore_ascii_case("HEAD") || matches!(response.status, 204 | 304);
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        response.status,
        reason(response.status)
    );
    for (name, value) in &response.headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    if !matches!(response.status, 204 | 304) {
        head.push_str("content-length: ");
        head.push_str(&response.body.len().to_string());
        head.push_str("\r\n");
    }
    head.push_str("connection: close\r\n\r\n");
    stream.write_all(head.as_bytes())?;
    if !no_body {
        stream.write_all(&response.body)?;
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn parses_a_request_with_repeated_headers_and_a_body() {
        let raw = b"POST /a/b?x=1 HTTP/1.1\r\nHost: h\r\nX-Multi: a\r\nx-multi: b\r\nContent-Length: 3\r\n\r\nabc";
        let request = read_request(&mut Cursor::new(&raw[..])).unwrap().unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.path(), "/a/b");
        assert_eq!(request.query(), Some("x=1"));
        assert_eq!(request.header("X-MULTI"), Some("a, b"));
        assert_eq!(request.body_text(), "abc");
    }

    #[test]
    fn decodes_chunked_bodies_and_refuses_garbage() {
        let raw = b"PUT / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x=y\r\nde\r\n0\r\nT: v\r\n\r\n";
        let request = read_request(&mut Cursor::new(&raw[..])).unwrap().unwrap();
        assert_eq!(request.body, b"abcde");
        assert_eq!(request.query(), None);
        assert!(read_request(&mut Cursor::new(&b""[..])).unwrap().is_none());
        assert!(read_request(&mut Cursor::new(&b"GET\r\n\r\n"[..])).is_err());
        assert!(read_request(&mut Cursor::new(&b"GET / HTTP/1.1\r\nbad\r\n\r\n"[..])).is_err());
        assert!(read_request(&mut Cursor::new(&b"GET / HTTP/1.1\r\n"[..])).is_err());
        let bad_length = b"GET / HTTP/1.1\r\ncontent-length: x\r\n\r\n";
        assert!(read_request(&mut Cursor::new(&bad_length[..])).is_err());
        let bad_chunk = b"GET / HTTP/1.1\r\ntransfer-encoding: chunked\r\n\r\nzz\r\n";
        assert!(read_request(&mut Cursor::new(&bad_chunk[..])).is_err());
    }

    #[test]
    fn writes_bodies_except_for_head_204_and_304() {
        let response = LoopbackResponse::new(200).header("x-a", "1").body("hi");
        let mut out = Vec::new();
        write_response(&mut out, "GET", &response).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\nx-a: 1\r\ncontent-length: 2\r\n"));
        assert!(text.ends_with("\r\n\r\nhi"));
        let mut out = Vec::new();
        write_response(&mut out, "HEAD", &response).unwrap();
        assert!(
            String::from_utf8(out)
                .unwrap()
                .ends_with("connection: close\r\n\r\n")
        );
        let mut out = Vec::new();
        write_response(&mut out, "GET", &LoopbackResponse::new(204).body("x")).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("content-length"));
        assert!(text.ends_with("\r\n\r\n"));
        assert_eq!(reason(299), "Status");
    }
}
