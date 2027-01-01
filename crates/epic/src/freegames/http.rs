//! HTTP for the free-games feature, behind [`Http`] so the tests answer from
//! fixtures and never touch the network. Tokens travel in headers, forms and
//! JSON bodies only: request debug output names the shape, never the values.

use std::fmt;
use std::time::Duration;

use anyhow::{anyhow, Result};
use serde_json::Value;

#[derive(Clone, PartialEq)]
pub enum Body {
    None,
    Form(Vec<(&'static str, String)>),
    Json(Value),
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Body::None => f.write_str("None"),
            Body::Form(form) => write!(f, "Form({} fields)", form.len()),
            Body::Json(Value::Object(map)) => write!(f, "Json(object, {} fields)", map.len()),
            Body::Json(Value::Array(items)) => write!(f, "Json(array, {} items)", items.len()),
            Body::Json(_) => f.write_str("Json(value)"),
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Body,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let headers: Vec<&str> = self.headers.iter().map(|(k, _)| *k).collect();
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &headers)
            .field("body", &self.body)
            .finish()
    }
}

impl Request {
    pub fn get(url: impl Into<String>, headers: Vec<(&'static str, String)>) -> Self {
        Self { method: "GET", url: url.into(), headers, body: Body::None }
    }

    pub fn post_json(url: impl Into<String>, headers: Vec<(&'static str, String)>, body: Value) -> Self {
        Self { method: "POST", url: url.into(), headers, body: Body::Json(body) }
    }

    pub fn post_form(url: impl Into<String>, headers: Vec<(&'static str, String)>, form: Vec<(&'static str, &str)>) -> Self {
        Self { method: "POST", url: url.into(), headers, body: Body::Form(form.into_iter().map(|(k, v)| (k, v.to_string())).collect()) }
    }

    pub fn post_empty(url: impl Into<String>, headers: Vec<(&'static str, String)>) -> Self {
        Self { method: "POST", url: url.into(), headers, body: Body::None }
    }
}

/// Sends a request; the status and the body's text come back whatever the status.
pub trait Http: Send + Sync {
    fn send(&self, req: Request) -> Result<(u16, String)>;
}

/// The network, through ureq.
pub struct Net {
    agent: ureq::Agent,
}

impl Default for Net {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .user_agent(concat!("Heronite/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Self { agent }
    }
}

impl Http for Net {
    fn send(&self, req: Request) -> Result<(u16, String)> {
        let host = url::Url::parse(&req.url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        // Tokens travel in headers and bodies only; errors name the host.
        let fail = |e: ureq::Error| anyhow!("{host}: {e}");
        let mut resp = match (&req.body, req.method) {
            (Body::None, "GET") => {
                let mut r = self.agent.get(&req.url);
                for (k, v) in &req.headers {
                    r = r.header(*k, v);
                }
                r.call().map_err(fail)?
            }
            (Body::None, _) => {
                let mut r = self.agent.post(&req.url);
                for (k, v) in &req.headers {
                    r = r.header(*k, v);
                }
                r.send_empty().map_err(fail)?
            }
            (Body::Form(form), _) => {
                let mut r = self.agent.post(&req.url);
                for (k, v) in &req.headers {
                    r = r.header(*k, v);
                }
                r.send_form(form.iter().map(|(k, v)| (*k, v.as_str()))).map_err(fail)?
            }
            (Body::Json(v), _) => {
                let mut r = self.agent.post(&req.url).header("Content-Type", "application/json");
                for (k, h) in &req.headers {
                    r = r.header(*k, h);
                }
                r.send(v.to_string()).map_err(fail)?
            }
        };
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().map_err(fail)?;
        Ok((status, text))
    }
}

/// Answers from a list, in order, and keeps the requests (tests).
#[cfg(test)]
pub struct Fake {
    answers: std::sync::Mutex<std::collections::VecDeque<Result<(u16, String), String>>>,
    sent: std::sync::Mutex<Vec<Request>>,
}

#[cfg(test)]
impl Fake {
    pub fn new(answers: &[(u16, &str)]) -> Self {
        let queue = answers.iter().map(|(s, b)| Ok((*s, b.to_string()))).collect();
        Self { answers: std::sync::Mutex::new(queue), sent: std::sync::Mutex::new(Vec::new()) }
    }

    pub fn sent(&self) -> Vec<Request> {
        self.sent.lock().unwrap().clone()
    }
}

#[cfg(test)]
impl Http for Fake {
    fn send(&self, req: Request) -> Result<(u16, String)> {
        self.sent.lock().unwrap().push(req);
        match self.answers.lock().unwrap().pop_front() {
            Some(Ok((status, body))) => Ok((status, body)),
            Some(Err(err)) => Err(anyhow!(err)),
            None => Err(anyhow!("no answer left")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_shows_tokens_or_bodies() {
        let req = Request::post_form(
            "https://example.test/token",
            vec![("Authorization", "Basic c2VjcmV0".into())],
            vec![("refresh_token", "super-secret-refresh"), ("grant_type", "refresh_token")],
        );
        let text = format!("{req:?}");
        assert!(!text.contains("c2VjcmV0"));
        assert!(!text.contains("super-secret-refresh"));
        assert!(text.contains("Authorization"));
        let json = Request::post_json(
            "https://example.test/buy",
            vec![("Authorization", "Bearer secret-access".into())],
            serde_json::json!({"lineOffers": [{"offerId": "x"}]}),
        );
        let text = format!("{json:?}");
        assert!(!text.contains("secret-access"));
        assert!(!text.contains("lineOffers"));
    }
}
