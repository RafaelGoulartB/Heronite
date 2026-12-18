//! What one call of a one-shot session ([`crate::session`]) may use.

use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    pub time: Duration,
    pub memory: usize,
    pub stack: usize,
    pub requests: u32,
    /// Time one request may take (never more than what is left of `time`).
    pub request_timeout: Duration,
    pub response_bytes: u64,
    pub total_bytes: u64,
    pub log_lines: u32,
    pub failures_in_a_row: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            time: Duration::from_secs(10),
            memory: 32 * 1024 * 1024,
            stack: 1024 * 1024,
            requests: 12,
            request_timeout: Duration::from_secs(8),
            response_bytes: 2 * 1024 * 1024,
            total_bytes: 6 * 1024 * 1024,
            log_lines: 20,
            failures_in_a_row: 5,
        }
    }
}
