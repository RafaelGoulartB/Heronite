//! The thin HTTP layer for the offers feeds, modelled on
//! `crates/gog/src/api.rs`: two shared `ureq` agents (one follows redirects,
//! one never does, for GamerPower's redirect verification) and only the few
//! calls the feeds need.

use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result};

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(15))).max_redirects(8).user_agent("Heronite").build().into()
    })
}

fn no_redirect_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(15))).max_redirects(0).user_agent("Heronite").build().into()
    })
}

/// GET `url` and return the body, failing on non-2xx statuses and on bodies
/// over `max_bytes`.
pub(crate) fn get_bytes(url: &str, timeout: Duration, max_bytes: usize) -> Result<Vec<u8>> {
    let mut resp = agent()
        .get(url)
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .call()
        .with_context(|| format!("GET {url}"))?;
    let status = resp.status().as_u16();
    if status / 100 != 2 {
        anyhow::bail!("{url}: HTTP {status}");
    }
    let bytes =
        resp.body_mut().with_config().limit(max_bytes as u64 + 1).read_to_vec().with_context(|| format!("reading body of {url}"))?;
    if bytes.len() > max_bytes {
        anyhow::bail!("{url}: response exceeded {max_bytes} bytes");
    }
    Ok(bytes)
}

/// HEAD `url` without following redirects: the status and the `Location`
/// header, for walking a redirect chain one hop at a time.
pub(crate) fn head_location(url: &str, timeout: Duration) -> Result<(u16, Option<String>)> {
    let resp = no_redirect_agent()
        .head(url)
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .call()
        .with_context(|| format!("HEAD {url}"))?;
    let location = resp.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string);
    Ok((resp.status().as_u16(), location))
}

/// Percent-encodes a query value.
pub(crate) fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(percent_encode("en-US"), "en-US");
        assert_eq!(percent_encode("a b/c=d+"), "a%20b%2Fc%3Dd%2B");
    }
}
