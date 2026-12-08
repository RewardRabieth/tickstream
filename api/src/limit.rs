//! Limits on login and sign-up attempts, against password guessing and bot sign-ups.
//!
//! Fixed windows kept in memory: "at most `max` attempts per `window` for this key".
//! Memory is fine here: one server, and a restart only resets the counters.
//! (With several servers this would move to the database or Redis.)

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::http::HeaderMap;

/// Above this many keys, expired ones are thrown away (so memory can't grow forever).
const CLEANUP_ABOVE: usize = 10_000;

pub struct Limiter {
    max: u32,
    window: Duration,
    buckets: Mutex<HashMap<String, Bucket>>,
}

struct Bucket {
    count: u32,
    since: Instant,
}

impl Limiter {
    pub fn new(max: u32, window: Duration) -> Self {
        Self {
            max,
            window,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Ok if another attempt is allowed, else how long until it is.
    pub fn check(&self, key: &str) -> Result<(), Duration> {
        self.check_at(key, Instant::now())
    }

    /// Count one attempt.
    pub fn hit(&self, key: &str) {
        self.hit_at(key, Instant::now());
    }

    /// Drop every key whose window is over. Run regularly, so addresses aren't kept
    /// longer than needed (the Privacy Policy promises about an hour at most).
    pub fn forget_expired(&self) {
        self.forget_expired_at(Instant::now());
    }

    fn forget_expired_at(&self, now: Instant) {
        let window = self.window;
        self.buckets
            .lock()
            .expect("limiter lock")
            .retain(|_, b| now < b.since + window);
    }

    /// Forget a key (e.g. after a successful login).
    pub fn reset(&self, key: &str) {
        self.buckets.lock().expect("limiter lock").remove(key);
    }

    fn check_at(&self, key: &str, now: Instant) -> Result<(), Duration> {
        let buckets = self.buckets.lock().expect("limiter lock");
        match buckets.get(key) {
            Some(b) if now < b.since + self.window && b.count >= self.max => {
                Err(b.since + self.window - now)
            }
            _ => Ok(()),
        }
    }

    fn hit_at(&self, key: &str, now: Instant) {
        if self.buckets.lock().expect("limiter lock").len() > CLEANUP_ABOVE {
            self.forget_expired_at(now); // under attack: don't wait for the regular sweep
        }
        let mut buckets = self.buckets.lock().expect("limiter lock");
        let bucket = buckets.entry(key.to_string()).or_insert(Bucket {
            count: 0,
            since: now,
        });
        if now >= bucket.since + self.window {
            *bucket = Bucket {
                count: 0,
                since: now,
            }; // the old window is over: start a new one
        }
        bucket.count += 1;
    }
}

/// All the limits the server uses.
pub struct Limits {
    pub login_ip: Limiter,
    pub login_email: Limiter,
    pub register_ip: Limiter,
    /// Behind our own proxy (Caddy) the visitor's address is in X-Forwarded-For.
    /// Only trust that header when we know a proxy sets it — anyone can send it.
    pub trust_proxy: bool,
}

impl Limits {
    pub fn new(trust_proxy: bool) -> Self {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        Self {
            login_ip: Limiter::new(10, minutes(15)),
            login_email: Limiter::new(5, minutes(15)),
            register_ip: Limiter::new(5, minutes(60)),
            trust_proxy,
        }
    }

    /// The visitor's IP address.
    /// Every 5 minutes, forget attempts whose window is over.
    pub fn start_sweeper(limits: std::sync::Arc<Limits>) {
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(5 * 60));
            loop {
                every.tick().await;
                limits.login_ip.forget_expired();
                limits.login_email.forget_expired();
                limits.register_ip.forget_expired();
            }
        });
    }

    pub fn client_ip(&self, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
        if self.trust_proxy {
            // The LAST entry is the one our proxy added; earlier ones the visitor can fake
            let forwarded = headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit(',').next())
                .and_then(|ip| ip.trim().parse().ok());
            if let Some(ip) = forwarded {
                return ip;
            }
        }
        peer.ip()
    }
}

/// "Try again in 3 minutes." for a wait time.
pub fn retry_message(wait: Duration) -> String {
    let minutes = wait.as_secs().div_ceil(60).max(1);
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    format!("Too many attempts. Try again in {minutes} {unit}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_max_and_opens_again_after_the_window() {
        let limiter = Limiter::new(3, Duration::from_secs(60));
        let t0 = Instant::now();
        for _ in 0..3 {
            assert!(limiter.check_at("ip", t0).is_ok());
            limiter.hit_at("ip", t0);
        }
        let wait = limiter
            .check_at("ip", t0 + Duration::from_secs(10))
            .unwrap_err();
        assert_eq!(wait, Duration::from_secs(50));
        assert!(limiter.check_at("other", t0).is_ok()); // keys are separate
        assert!(limiter.check_at("ip", t0 + Duration::from_secs(60)).is_ok());
        limiter.hit_at("ip", t0 + Duration::from_secs(61)); // new window starts at 1
        assert!(limiter.check_at("ip", t0 + Duration::from_secs(62)).is_ok());
    }

    #[test]
    fn expired_keys_are_forgotten() {
        let limiter = Limiter::new(5, Duration::from_secs(60));
        let t0 = Instant::now();
        limiter.hit_at("1.2.3.4", t0);
        limiter.forget_expired_at(t0 + Duration::from_secs(30));
        assert_eq!(limiter.buckets.lock().unwrap().len(), 1); // still in its window
        limiter.forget_expired_at(t0 + Duration::from_secs(60));
        assert!(limiter.buckets.lock().unwrap().is_empty());
    }

    #[test]
    fn reset_clears_a_key() {
        let limiter = Limiter::new(1, Duration::from_secs(60));
        limiter.hit("a@b.co");
        assert!(limiter.check("a@b.co").is_err());
        limiter.reset("a@b.co");
        assert!(limiter.check("a@b.co").is_ok());
    }

    #[test]
    fn client_ip_only_trusts_the_proxy_when_told_to() {
        let peer: SocketAddr = "10.0.0.2:5555".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "6.6.6.6, 203.0.113.7".parse().unwrap());
        assert_eq!(
            Limits::new(false).client_ip(peer, &headers).to_string(),
            "10.0.0.2"
        );
        assert_eq!(
            Limits::new(true).client_ip(peer, &headers).to_string(),
            "203.0.113.7"
        );
    }

    #[test]
    fn messages() {
        assert_eq!(
            retry_message(Duration::from_secs(30)),
            "Too many attempts. Try again in 1 minute."
        );
        assert_eq!(
            retry_message(Duration::from_secs(150)),
            "Too many attempts. Try again in 3 minutes."
        );
    }
}
