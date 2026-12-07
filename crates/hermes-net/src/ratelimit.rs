//! Per-host rate limit (token bucket), e.g. Modrinth 300 req/min.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;

/// `requests` requests every `per`, with bursts of up to `requests`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit {
    pub requests: u32,
    pub per: Duration,
}

impl RateLimit {
    pub const fn per_minute(requests: u32) -> Self {
        Self { requests, per: Duration::from_secs(60) }
    }
    pub const fn per_second(requests: u32) -> Self {
        Self { requests, per: Duration::from_secs(1) }
    }
    /// Limit recommended by the Modrinth API.
    pub const MODRINTH: Self = Self::per_minute(300);
}

#[derive(Debug)]
struct Bucket {
    tokens: f64,
    last: Instant,
}

/// Async token bucket.
#[derive(Debug)]
pub(crate) struct RateLimiter {
    capacity: f64,
    /// Tokens per second.
    rate: f64,
    bucket: Mutex<Bucket>,
}

impl RateLimiter {
    pub(crate) fn new(limit: RateLimit) -> Self {
        let capacity = f64::from(limit.requests.max(1));
        let rate = capacity / limit.per.as_secs_f64().max(0.001);
        Self { capacity, rate, bucket: Mutex::new(Bucket { tokens: capacity, last: Instant::now() }) }
    }

    /// Waits until a token is available and takes it.
    pub(crate) async fn acquire(&self) {
        loop {
            let wait = {
                let mut b = self.bucket.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let now = Instant::now();
                let elapsed = now.saturating_duration_since(b.last).as_secs_f64();
                b.tokens = (b.tokens + elapsed * self.rate).min(self.capacity);
                b.last = now;
                if b.tokens >= 1.0 {
                    b.tokens -= 1.0;
                    return;
                }
                Duration::from_secs_f64((1.0 - b.tokens) / self.rate)
            };
            tokio::time::sleep(wait).await;
        }
    }
}

/// Per-host limits (shared between clones of [`crate::HttpClient`]).
#[derive(Debug, Clone, Default)]
pub(crate) struct HostLimits {
    map: Arc<HashMap<String, Arc<RateLimiter>>>,
}

impl HostLimits {
    pub(crate) fn insert(&mut self, host: &str, limit: RateLimit) {
        Arc::make_mut(&mut self.map).insert(host.to_ascii_lowercase(), Arc::new(RateLimiter::new(limit)));
    }

    pub(crate) async fn acquire(&self, url: &str) {
        if self.map.is_empty() {
            return;
        }
        if let Some(host) = host_of(url)
            && let Some(l) = self.map.get(&host)
        {
            l.acquire().await;
        }
    }
}

pub(crate) fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_ascii_lowercase))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn token_bucket_spaces_requests() {
        let l = RateLimiter::new(RateLimit::per_second(2));
        let start = Instant::now();
        for _ in 0..6 {
            l.acquire().await;
        }
        // burst of 2 + 4 at 2/s = ~2s
        let el = start.elapsed();
        assert!(el >= Duration::from_millis(1900) && el < Duration::from_millis(2600), "{el:?}");
    }
}
