//! The HTTP every provider shares: one agent, the provider's API base and
//! credentials, JSON and GraphQL calls, streamed downloads, and errors that
//! say which credential to check.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use slicecraft_application::library::Credentials;
use ureq::{Agent, Request, Response};
use url::Url;

use crate::cache::Cache;
use crate::{clean, Spec};

/// The most one download may take. Far above any model file, and still an
/// end for a server that never stops sending.
const MAX_BYTES: u64 = 4 << 30;
const MAX_TIME: Duration = Duration::from_secs(60 * 60);

/// Whether a reply may come from, and go to, the cache: only metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Call {
    Live,
    Cached,
}

/// Redirects drop `Authorization` (ureq's default), so a token never
/// reaches a CDN a download is redirected to.
pub(crate) fn agent() -> Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(120))
        .user_agent(concat!("slicecraft/", env!("CARGO_PKG_VERSION")))
        .build()
}

pub(crate) struct Http {
    spec: &'static Spec,
    site: String,
    agent: Agent,
    credentials: Arc<Credentials>,
    cache: Option<Cache>,
    /// A session token the provider gave in exchange for a credential.
    session: Mutex<Option<String>>,
}

impl Http {
    pub fn new(
        spec: &'static Spec,
        site: String,
        agent: Agent,
        credentials: Arc<Credentials>,
        cache: Option<Cache>,
    ) -> Self {
        Self {
            spec,
            site: site.trim_end_matches('/').to_string(),
            agent,
            credentials,
            cache,
            session: Mutex::new(None),
        }
    }

    pub fn site(&self) -> &str {
        &self.site
    }

    /// `path` on the API base.
    pub fn api(&self, path: &str) -> Result<String> {
        if !(self.site.starts_with("https://") || self.site.starts_with("http://")) {
            bail!(
                "{} needs an http:// or https:// address: {}",
                self.spec.name,
                self.where_to_set("url")
            );
        }
        Ok(format!("{}{path}", self.site))
    }

    /// Whether `url` is on the API's scheme, host, and port: only there do
    /// credentials go.
    pub fn is_api(&self, url: &str) -> bool {
        let origin = |u: &str| {
            let u = Url::parse(u).ok()?;
            Some((
                u.scheme().to_string(),
                u.host_str()?.to_string(),
                u.port_or_known_default(),
            ))
        };
        origin(url).is_some_and(|o| Some(o) == origin(&self.site))
    }

    pub fn where_to_set(&self, field: &str) -> String {
        self.credentials.where_to_set(self.spec.name, field)
    }

    pub fn secret(&self, field: &str) -> Result<String> {
        self.credentials.require(self.spec.name, field)
    }

    pub fn has_secret(&self, field: &str) -> bool {
        self.credentials.get(self.spec.name, field).is_some()
    }

    /// `request` with `Authorization: Bearer <field>`.
    pub fn authorized(&self, request: Request, field: &str) -> Result<Request> {
        Ok(request.set("Authorization", &bearer(&self.secret(field)?)))
    }

    /// The session token, made once by `login`. Only PrintStash's account
    /// keys need one.
    pub fn session(&self, login: impl FnOnce() -> Result<String>) -> Result<String> {
        let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(token) = &*session {
            return Ok(token.clone());
        }
        let token = login()?;
        *session = Some(token.clone());
        Ok(token)
    }

    pub fn get(&self, url: &str) -> Request {
        self.agent.get(url)
    }

    pub fn post(&self, url: &str) -> Request {
        self.agent.post(url)
    }

    /// The response as JSON; `body` makes it a JSON POST. A `Cached` call
    /// is answered from the cache when it holds a recent reply, and a reply
    /// without GraphQL `errors` is kept. A metadata call has 30 s in all.
    pub fn json(&self, call: Call, request: Request, body: Option<&Value>) -> Result<Value> {
        // Replies differ by request and by whose credentials asked; the
        // configured credentials, not a session token made per command.
        let owned = [
            request.method().to_string(),
            request.url().to_string(),
            body.map(Value::to_string).unwrap_or_default(),
            self.spec
                .credentials
                .iter()
                .map(|f| self.credentials.get(self.spec.name, f).unwrap_or_default())
                .collect::<Vec<_>>()
                .join("\n"),
        ];
        let key = owned.each_ref().map(String::as_str);
        let cache = self.cache.as_ref().filter(|_| call == Call::Cached);
        if let Some(text) = cache.and_then(|c| c.get(self.spec.name, &key)) {
            if let Ok(value) = serde_json::from_str(&text) {
                return Ok(value);
            }
        }
        let request = request.timeout(Duration::from_secs(30));
        let text = self.call(request, body)?.into_string()?;
        let value: Value = serde_json::from_str(&text).map_err(|_| {
            anyhow!(
                "{} answered with something other than JSON: {}",
                self.spec.name,
                excerpt(&text)
            )
        })?;
        if let Some(cache) = cache.filter(|_| value.get("errors").is_none_or(Value::is_null)) {
            cache.put(self.spec.name, &key, &text);
        }
        Ok(value)
    }

    /// `request` with `Authorization: Bearer <field>`, as JSON.
    pub fn authorized_json(&self, call: Call, request: Request, field: &str) -> Result<Value> {
        self.json(call, self.authorized(request, field)?, None)
    }

    /// A GraphQL call's `data`; its first error fails it.
    pub fn graphql(
        &self,
        call: Call,
        request: Request,
        query: &str,
        variables: Value,
    ) -> Result<Value> {
        self.graphql_reply(call, request, query, variables)?
            .map_err(|message| anyhow!("{}: {message}", self.spec.name))
    }

    /// A GraphQL call that reached the server: its `data`, or the message
    /// of its first error. Failing to reach it is the outer error.
    pub fn graphql_reply(
        &self,
        call: Call,
        request: Request,
        query: &str,
        variables: Value,
    ) -> Result<std::result::Result<Value, String>> {
        let body = json!({"query": query, "variables": variables});
        let reply = self.json(call, request, Some(&body))?;
        Ok(match reply["errors"].as_array().and_then(|e| e.first()) {
            Some(error) => Err(error["message"]
                .as_str()
                .map_or("GraphQL error".into(), clean)),
            None => Ok(reply["data"].clone()),
        })
    }

    /// Stream the response body into `to`.
    pub fn save(&self, request: Request, to: &mut dyn Write) -> Result<u64> {
        // Not the request's own timeout: that would replace the one for a
        // single read, which ends a stalled download much sooner.
        copy_within(
            self.call(request, None)?.into_reader(),
            to,
            MAX_BYTES,
            MAX_TIME,
        )
    }

    fn call(&self, request: Request, body: Option<&Value>) -> Result<Response> {
        let url = request.url().to_string();
        let host = request.request_url().ok().map(|u| u.host().to_string());
        let sent = match body {
            Some(body) => request
                .set("Content-Type", "application/json")
                .send_string(&body.to_string()),
            None => request.call(),
        };
        match sent {
            Ok(response) => Ok(response),
            Err(ureq::Error::Status(code, response)) => {
                let text = response.into_string().unwrap_or_default();
                let mut message = format!("{} answered HTTP {code}", self.spec.name);
                if !text.trim().is_empty() {
                    message += &format!(": {}", excerpt(&text));
                }
                if matches!(code, 401 | 403) && self.is_api(&url) {
                    let check: Vec<_> = self
                        .spec
                        .credentials
                        .iter()
                        .map(|f| self.where_to_set(f))
                        .collect();
                    message += &format!(". Check {}", check.join(" and "));
                }
                Err(HttpStatus { code, message }.into())
            }
            // The kind only: ureq's full message can quote a header line,
            // which may be a token.
            Err(ureq::Error::Transport(t)) => Err(anyhow!(
                "cannot reach {} at {}: {}",
                self.spec.name,
                host.unwrap_or_default(),
                t.kind()
            )),
        }
    }
}

/// Copy `from` into `to`, at most `max_bytes` and for at most `max_time`.
fn copy_within(
    mut from: impl Read,
    to: &mut dyn Write,
    max_bytes: u64,
    max_time: Duration,
) -> Result<u64> {
    let start = Instant::now();
    let mut buffer = vec![0; 64 * 1024];
    let mut total = 0;
    loop {
        let n = match from.read(&mut buffer) {
            Ok(0) => return Ok(total),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        total += n as u64;
        if total > max_bytes {
            bail!(
                "the download is larger than {} MB; stopped",
                max_bytes >> 20
            );
        }
        if start.elapsed() > max_time {
            bail!(
                "the download took longer than {} minutes; stopped",
                max_time.as_secs() / 60
            );
        }
        to.write_all(&buffer[..n])?;
    }
}

/// A reply with an error status, so a provider can tell a refusal from a
/// failure.
#[derive(Debug)]
pub(crate) struct HttpStatus {
    pub code: u16,
    message: String,
}

impl std::fmt::Display for HttpStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HttpStatus {}

/// Whether `error` is the server refusing access (HTTP 401 or 403).
pub(crate) fn refused(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<HttpStatus>()
        .is_some_and(|s| matches!(s.code, 401 | 403))
}

/// Whether `error` is the server not understanding the request (HTTP 400),
/// which is also how some answer a GraphQL field they do not have.
pub(crate) fn misunderstood(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<HttpStatus>()
        .is_some_and(|s| s.code == 400)
}

/// The start of a reply on one line, for an error message.
fn excerpt(text: &str) -> String {
    let line = clean(text).split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(300) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

/// `Authorization: Bearer <token>`.
pub(crate) fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_has_an_end() {
        let hour = Duration::from_secs(3600);
        let mut out = Vec::new();
        assert_eq!(
            copy_within(&[7; 100][..], &mut out, 100, hour).unwrap(),
            100
        );
        assert_eq!(out, [7; 100]);
        let endless = || std::io::repeat(0);
        let e = copy_within(endless(), &mut std::io::sink(), 3 << 20, hour).unwrap_err();
        assert!(e.to_string().contains("larger than 3 MB"), "{e}");
        let e = copy_within(endless(), &mut std::io::sink(), u64::MAX, Duration::ZERO);
        assert!(e.unwrap_err().to_string().contains("took longer"));
    }

    #[test]
    fn a_servers_escape_sequences_do_not_reach_the_terminal() {
        assert_eq!(
            excerpt("no\u{1b}[31m\n such\u{7}  file"),
            "no [31m such file"
        );
    }

    #[test]
    fn credentials_go_only_to_the_api_origin() {
        let credentials = Credentials::new("s.json", None, |_| None).unwrap();
        let http = Http::new(
            &crate::thingiverse::SPEC,
            "https://api.thingiverse.com/".into(),
            agent(),
            Arc::new(credentials),
            None,
        );
        assert!(http.is_api("https://api.thingiverse.com/files/1/download"));
        assert!(http.is_api("https://api.thingiverse.com:443/x"));
        assert!(!http.is_api("https://api.thingiverse.com.evil.example/x"));
        assert!(!http.is_api("http://api.thingiverse.com/x"));
        assert!(!http.is_api("https://cdn.thingiverse.com/x"));
        assert!(!http.is_api("not a url"));
    }

    #[test]
    fn metadata_replies_are_cached_per_credential_and_errors_are_not() {
        use crate::test_server::{library_with, Server};
        use serde_json::json;
        let dir =
            std::env::temp_dir().join(format!("slicecraft-http-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = |read| Some(Cache::new(dir.clone(), Duration::from_secs(600), read));
        let server = Server::start();
        server.post(
            "/graphql",
            "query Creation",
            json!({"data": {"creation": {"name": "Vase"}}}),
        );
        server.post(
            "/graphql",
            "query Files",
            json!({"errors": [{"message": "not yours"}]}),
        );
        let me = [("username", "me"), ("api_key", "k")];
        let lib = library_with(&server, "cults3d", &me, cache(true));
        lib.model("vase").unwrap();
        lib.model("vase").unwrap();
        assert_eq!(
            server.count("query Creation"),
            1,
            "the second answer came from the cache"
        );
        assert_eq!(server.count("query Files"), 2, "an error reply is not kept");
        // Another account asks for itself.
        library_with(
            &server,
            "cults3d",
            &[("username", "you"), ("api_key", "k")],
            cache(true),
        )
        .model("vase")
        .unwrap();
        assert_eq!(server.count("query Creation"), 2);
        // Refreshing asks again, and keeps what it got.
        library_with(&server, "cults3d", &me, cache(false))
            .model("vase")
            .unwrap();
        assert_eq!(server.count("query Creation"), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reply_without_a_model_is_no_model() {
        use crate::test_server::{library, Server};
        let server = Server::start();
        server.get(
            "/v1/design-service/design/9",
            serde_json::json!({"code": 2}),
        );
        let e = format!(
            "{:#}",
            library(&server, "makerworld", &[]).model("9").unwrap_err()
        );
        assert!(e.contains("no such model"), "{e}");
    }
}
