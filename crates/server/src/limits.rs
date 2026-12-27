//! Request limits that keep one client from filling the database.

use axum::http::HeaderMap;
use std::collections::HashMap;
use std::hash::Hash;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Mutex;
use std::time::Instant;

const PRUNE_THRESHOLD: usize = 1_024;

/// Token buckets, one per key. A key starts with `burst` tokens and regains `per_hour` an hour.
pub struct RateLimiter<K> {
    burst: f64,
    refill_per_sec: f64,
    buckets: Mutex<HashMap<K, (f64, Instant)>>,
}

impl<K: Eq + Hash> RateLimiter<K> {
    pub fn new(burst: f64, per_hour: f64) -> Self {
        Self {
            burst,
            refill_per_sec: per_hour / 3_600.0,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Spends one token for `key`, or returns `false` if none are left.
    pub fn allow(&self, key: K) -> bool {
        self.allow_at(key, Instant::now())
    }

    fn allow_at(&self, key: K, now: Instant) -> bool {
        let level = |tokens: f64, since: Instant| {
            (tokens + now.duration_since(since).as_secs_f64() * self.refill_per_sec).min(self.burst)
        };
        let mut map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > PRUNE_THRESHOLD {
            // A full bucket behaves exactly like a missing one.
            map.retain(|_, (tokens, since)| level(*tokens, *since) < self.burst);
        }
        let bucket = map.entry(key).or_insert((self.burst, now));
        *bucket = (level(bucket.0, bucket.1), now);
        if bucket.0 < 1.0 {
            return false;
        }
        bucket.0 -= 1.0;
        true
    }
}

/// The address to rate-limit an unauthenticated request by, or `None` if it cannot be told apart
/// from other clients (local requests, or a reverse proxy we do not recognize).
///
/// `Fly-Client-IP` is set by Fly's proxy and is only trusted there; anywhere else a client could
/// send any value it likes.
pub fn client_ip(headers: &HeaderMap, peer: Option<SocketAddr>, on_fly: bool) -> Option<IpAddr> {
    let ip = if on_fly {
        headers.get("fly-client-ip")?.to_str().ok()?.parse().ok()?
    } else {
        peer?.ip()
    };
    match ip.to_canonical() {
        ip if ip.is_loopback() => None,
        // One IPv6 customer usually controls a whole /64.
        IpAddr::V6(v6) => {
            let [a, b, c, d, ..] = v6.segments();
            Some(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0).into())
        }
        v4 => Some(v4),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn limiter_spends_burst_then_refills_per_key() {
        let lim = RateLimiter::new(2.0, 60.0);
        let t0 = Instant::now();
        assert!(lim.allow_at("a", t0) && lim.allow_at("a", t0));
        assert!(!lim.allow_at("a", t0));
        assert!(lim.allow_at("b", t0));
        assert!(!lim.allow_at("a", t0 + Duration::from_secs(30)));
        assert!(lim.allow_at("a", t0 + Duration::from_secs(61)));
        assert!(!lim.allow_at("a", t0 + Duration::from_secs(61)));
    }

    #[test]
    fn limiter_forgets_only_full_buckets() {
        let lim = RateLimiter::new(1.0, 60.0);
        let t0 = Instant::now();
        for i in 0..=PRUNE_THRESHOLD as u32 {
            assert!(lim.allow_at(i, t0));
        }
        assert!(!lim.allow_at(0, t0 + Duration::from_secs(1)));
        assert!(lim.allow_at(u32::MAX, t0 + Duration::from_secs(120)));
        assert_eq!(lim.buckets.lock().unwrap().len(), 1);
    }

    #[test]
    fn client_ip_trusts_the_fly_header_only_on_fly() {
        let mut h = HeaderMap::new();
        h.insert("fly-client-ip", "203.0.113.9".parse().unwrap());
        let peer: SocketAddr = "198.51.100.4:5000".parse().unwrap();
        let ip = |s: &str| Some(s.parse::<IpAddr>().unwrap());
        assert_eq!(client_ip(&h, Some(peer), true), ip("203.0.113.9"));
        assert_eq!(client_ip(&h, Some(peer), false), ip("198.51.100.4"));
        assert_eq!(client_ip(&HeaderMap::new(), Some(peer), true), None);
        let local: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        assert_eq!(client_ip(&h, Some(local), false), None);
        h.insert("fly-client-ip", "2001:db8:1:2:3:4:5:6".parse().unwrap());
        assert_eq!(client_ip(&h, None, true), ip("2001:db8:1:2::"));
    }
}
