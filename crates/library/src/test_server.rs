//! A local HTTP server for the provider tests: canned replies by method,
//! path, and a piece of the body, and every request kept for checks.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use slicecraft_application::library::Credentials;
use slicecraft_application::ports::ModelLibrary;

struct Route {
    method: &'static str,
    /// The path with its query.
    path: String,
    /// Text the body must hold.
    body_has: String,
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    headers: Vec<(String, String)>,
    pub body: String,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

#[derive(Default)]
struct State {
    routes: Vec<Route>,
    requests: Vec<Request>,
}

pub struct Server {
    base: String,
    state: Arc<Mutex<State>>,
}

impl Server {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                answer(stream, &shared);
            }
        });
        Self { base, state }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn route(
        &self,
        method: &'static str,
        path: &str,
        body_has: &str,
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) {
        self.state.lock().unwrap().routes.push(Route {
            method,
            path: path.into(),
            body_has: body_has.into(),
            status,
            headers,
            body,
        });
    }

    pub fn get(&self, path: &str, reply: Value) {
        self.route(
            "GET",
            path,
            "",
            200,
            json_type(),
            reply.to_string().into_bytes(),
        );
    }

    pub fn post(&self, path: &str, body_has: &str, reply: Value) {
        self.route(
            "POST",
            path,
            body_has,
            200,
            json_type(),
            reply.to_string().into_bytes(),
        );
    }

    pub fn file(&self, path: &str, bytes: &[u8]) {
        self.route("GET", path, "", 200, Vec::new(), bytes.to_vec());
    }

    pub fn status(&self, method: &'static str, path: &str, status: u16, reply: &str) {
        self.route(
            method,
            path,
            "",
            status,
            Vec::new(),
            reply.as_bytes().to_vec(),
        );
    }

    pub fn redirect(&self, path: &str, to: &str) {
        self.route(
            "GET",
            path,
            "",
            302,
            vec![("Location".into(), to.into())],
            Vec::new(),
        );
    }

    /// How many requests had `text` in their path or body.
    pub fn count(&self, text: &str) -> usize {
        let state = self.state.lock().unwrap();
        state
            .requests
            .iter()
            .filter(|r| r.path.contains(text) || r.body.contains(text))
            .count()
    }

    /// The first request whose path or body holds `text`.
    pub fn request(&self, text: &str) -> Request {
        let state = self.state.lock().unwrap();
        state
            .requests
            .iter()
            .find(|r| r.path.contains(text) || r.body.contains(text))
            .cloned()
            .unwrap_or_else(|| panic!("no request with {text}: {:?}", state.requests))
    }
}

fn json_type() -> Vec<(String, String)> {
    vec![("Content-Type".into(), "application/json".into())]
}

fn answer(stream: TcpStream, state: &Mutex<State>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut parts = line.split_whitespace();
    let (method, path) = (
        parts.next().unwrap_or_default().to_string(),
        parts.next().unwrap_or_default().to_string(),
    );
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((k, v)) = header.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let length = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let request = Request {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    };
    let mut state = state.lock().unwrap();
    let reply = state
        .routes
        .iter()
        .find(|r| {
            r.method == request.method
                && r.path == request.path
                && request.body.contains(&r.body_has)
        })
        .map(|r| (r.status, r.headers.clone(), r.body.clone()))
        .unwrap_or((404, Vec::new(), b"no route".to_vec()));
    state.requests.push(request);
    drop(state);
    let (status, headers, body) = reply;
    let mut out = stream;
    let mut head = format!(
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in headers {
        head += &format!("{k}: {v}\r\n");
    }
    head += "\r\n";
    let _ = out.write_all(head.as_bytes());
    let _ = out.write_all(&body);
}

/// The provider `name` with its API on `server` and these secrets.
pub fn library(server: &Server, name: &str, secrets: &[(&str, &str)]) -> Box<dyn ModelLibrary> {
    library_with(server, name, secrets, None)
}

/// [`library`] keeping replies in `cache`.
pub fn library_with(
    server: &Server,
    name: &str,
    secrets: &[(&str, &str)],
    cache: Option<crate::Cache>,
) -> Box<dyn ModelLibrary> {
    let mut fields: serde_json::Map<String, Value> = secrets
        .iter()
        .map(|(k, v)| (k.to_string(), Value::from(*v)))
        .collect();
    fields.insert("url".into(), Value::from(server.base.clone()));
    let text = serde_json::json!({ name: fields }).to_string();
    let credentials = Credentials::new("secrets.json", Some(&text), |_| None).unwrap();
    crate::libraries(Arc::new(credentials), cache)
        .into_iter()
        .find(|l| l.info().name == name)
        .unwrap()
}
