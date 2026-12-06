//! Client IP extraction that does not trust attacker-controlled headers.
//!
//! X-Forwarded-For is appended to by each proxy, so the *rightmost* entries are the
//! trustworthy ones. With `hops` trusted proxies we take the entry that the outermost
//! trusted proxy recorded (hops-th from the right). Anything the client put on the left
//! is ignored — that is what the Django setup got wrong (it used the whole header).

use axum::http::HeaderMap;
use std::net::{IpAddr, SocketAddr};

pub fn client_ip(headers: &HeaderMap, peer: Option<SocketAddr>, hops: usize) -> IpAddr {
    if hops > 0 {
        if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            let parts: Vec<&str> = xff.split(',').map(str::trim).collect();
            if parts.len() >= hops {
                if let Ok(ip) = parts[parts.len() - hops].parse::<IpAddr>() {
                    return ip;
                }
            }
        }
    }
    peer.map(|p| p.ip())
        .unwrap_or(IpAddr::from([0, 0, 0, 0]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn h(v: &str) -> HeaderMap {
        let mut m = HeaderMap::new();
        m.insert("x-forwarded-for", HeaderValue::from_str(v).unwrap());
        m
    }

    #[test]
    fn spoofed_left_entries_are_ignored() {
        // client sent "1.1.1.1", our proxy appended the real peer 9.9.9.9
        let ip = client_ip(&h("1.1.1.1, 9.9.9.9"), None, 1);
        assert_eq!(ip.to_string(), "9.9.9.9");
    }

    #[test]
    fn falls_back_to_peer() {
        let peer: SocketAddr = "7.7.7.7:1234".parse().unwrap();
        assert_eq!(client_ip(&HeaderMap::new(), Some(peer), 1).to_string(), "7.7.7.7");
        assert_eq!(client_ip(&h("1.1.1.1"), Some(peer), 0).to_string(), "7.7.7.7");
    }
}
