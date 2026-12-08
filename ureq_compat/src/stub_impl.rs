//! Offline implementation used on the web: every request fails.

use std::io::Read;
use std::time::Duration;

#[derive(Debug)]
pub struct Transport {
    message: String,
}

impl Transport {
    pub fn message(&self) -> Option<&str> {
        Some(&self.message)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Status(code, _) => write!(f, "HTTP status {code}"),
            Error::Transport(t) => write!(f, "{}", t),
        }
    }
}

impl std::fmt::Display for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

#[derive(Debug)]
pub enum Error {
    Status(u16, Response),
    Transport(Transport),
}

#[derive(Debug, Clone)]
pub struct AgentBuilder;

impl AgentBuilder {
    pub fn new() -> Self {
        AgentBuilder
    }
    pub fn timeout_connect(self, _timeout: Duration) -> Self {
        self
    }
    pub fn timeout_read(self, _timeout: Duration) -> Self {
        self
    }
    pub fn timeout_write(self, _timeout: Duration) -> Self {
        self
    }
    pub fn redirects(self, _n: usize) -> Self {
        self
    }
    pub fn build(self) -> Agent {
        Agent
    }
}

impl Default for AgentBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Agent;

impl Agent {
    pub fn request(&self, _method: &str, _url: &str) -> Request {
        Request
    }
    pub fn get(&self, _url: &str) -> Request {
        Request
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Request;

impl Request {
    pub fn set(self, _name: &str, _value: &str) -> Request {
        self
    }
    pub fn call(self) -> Result<Response, Error> {
        Err(transport_disabled())
    }
    pub fn send_bytes(self, _body: &[u8]) -> Result<Response, Error> {
        Err(transport_disabled())
    }
}

fn transport_disabled() -> Error {
    Error::Transport(Transport {
        message: "network access is unavailable in the web build".to_string(),
    })
}

#[derive(Debug)]
pub struct Response {
    status_code: u16,
    status_line: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    pub fn status(&self) -> u16 {
        self.status_code
    }
    pub fn status_text(&self) -> &'static str {
        self.status_line
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
    pub fn get_url(&self) -> &str {
        ""
    }
    pub fn headers_names(&self) -> Vec<String> {
        self.headers.iter().map(|(k, _)| k.clone()).collect()
    }
    pub fn into_reader(self) -> Box<dyn Read + Send + Sync + 'static> {
        Box::new(std::io::Cursor::new(self.body))
    }
}
