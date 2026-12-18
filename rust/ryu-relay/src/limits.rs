//! Operational limits for a publicly exposed relay and their environment configuration.
//!
//! The defaults are generous for LAN play (Create room in the desktop app) and the deploy file sets
//! `RYU_RELAY_TRUST_PROXY=1` so the per-IP cap sees the client behind Cloudflare and Traefik.

use std::net::IpAddr;
use std::time::Duration;

/// Accepted players (distinct online names) in one room.
pub const DEFAULT_MAX_PLAYERS_PER_ROOM: usize = 8;
/// Active rooms at once (a room counts while at least one connection is joined).
pub const DEFAULT_MAX_ROOMS: usize = 64;
/// Concurrent WebSocket connections overall.
pub const DEFAULT_MAX_CONNECTIONS: usize = 128;
/// Concurrent WebSocket connections from one client IP.
pub const DEFAULT_MAX_CONNECTIONS_PER_IP: usize = 16;
/// How long a new socket has to say `hello`.
pub const DEFAULT_HELLO_TIMEOUT_SECS: u64 = 10;
/// How long a joined connection may stay silent before it is closed.
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 120;

pub const ENV_MAX_PLAYERS: &str = "RYU_RELAY_MAX_PLAYERS";
pub const ENV_MAX_ROOMS: &str = "RYU_RELAY_MAX_ROOMS";
pub const ENV_MAX_CONNECTIONS: &str = "RYU_RELAY_MAX_CONNECTIONS";
pub const ENV_MAX_CONNECTIONS_PER_IP: &str = "RYU_RELAY_MAX_CONNECTIONS_PER_IP";
pub const ENV_HELLO_TIMEOUT_SECS: &str = "RYU_RELAY_HELLO_TIMEOUT_SECS";
pub const ENV_IDLE_TIMEOUT_SECS: &str = "RYU_RELAY_IDLE_TIMEOUT_SECS";
pub const ENV_TRUST_PROXY: &str = "RYU_RELAY_TRUST_PROXY";

/// The relay's bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_players_per_room: usize,
    pub max_rooms: usize,
    pub max_connections: usize,
    pub max_connections_per_ip: usize,
    pub hello_timeout: Duration,
    pub idle_timeout: Duration,
    pub trust_proxy: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_players_per_room: DEFAULT_MAX_PLAYERS_PER_ROOM,
            max_rooms: DEFAULT_MAX_ROOMS,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_connections_per_ip: DEFAULT_MAX_CONNECTIONS_PER_IP,
            hello_timeout: Duration::from_secs(DEFAULT_HELLO_TIMEOUT_SECS),
            idle_timeout: Duration::from_secs(DEFAULT_IDLE_TIMEOUT_SECS),
            trust_proxy: false,
        }
    }
}

impl Limits {
    /// Read the `RYU_RELAY_*` overrides from the process environment.
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Read overrides through `lookup` (pure, so tests never mutate the environment).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let defaults = Self::default();
        Ok(Self {
            max_players_per_room: parse_positive(
                &lookup,
                ENV_MAX_PLAYERS,
                defaults.max_players_per_room,
            )?,
            max_rooms: parse_positive(&lookup, ENV_MAX_ROOMS, defaults.max_rooms)?,
            max_connections: parse_positive(
                &lookup,
                ENV_MAX_CONNECTIONS,
                defaults.max_connections,
            )?,
            max_connections_per_ip: parse_positive(
                &lookup,
                ENV_MAX_CONNECTIONS_PER_IP,
                defaults.max_connections_per_ip,
            )?,
            hello_timeout: Duration::from_secs(parse_positive(
                &lookup,
                ENV_HELLO_TIMEOUT_SECS,
                DEFAULT_HELLO_TIMEOUT_SECS as usize,
            )? as u64),
            idle_timeout: Duration::from_secs(parse_positive(
                &lookup,
                ENV_IDLE_TIMEOUT_SECS,
                DEFAULT_IDLE_TIMEOUT_SECS as usize,
            )? as u64),
            trust_proxy: parse_bool(&lookup, ENV_TRUST_PROXY, defaults.trust_proxy)?,
        })
    }

    /// The client address the per-IP cap counts.
    ///
    /// `CF-Connecting-IP` (then the first entry of `X-Forwarded-For`) is used only when
    /// `trust_proxy` is set; otherwise the socket peer wins and spoofed headers are ignored.
    pub fn client_ip(
        &self,
        peer: IpAddr,
        cf_connecting_ip: Option<&str>,
        forwarded_for: Option<&str>,
    ) -> IpAddr {
        if self.trust_proxy {
            if let Some(ip) = cf_connecting_ip.and_then(parse_ip) {
                return ip;
            }
            if let Some(ip) = forwarded_for
                .and_then(|value| value.split(',').next())
                .and_then(parse_ip)
            {
                return ip;
            }
        }
        peer
    }
}

fn parse_ip(value: &str) -> Option<IpAddr> {
    value.trim().parse::<IpAddr>().ok()
}

/// The variable's value, trimmed; unset and empty both mean "use the default".
fn env_value(lookup: &impl Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    lookup(key)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn parse_positive(
    lookup: &impl Fn(&str) -> Option<String>,
    key: &str,
    default: usize,
) -> Result<usize, String> {
    let Some(raw) = env_value(lookup, key) else {
        return Ok(default);
    };
    match raw.parse::<usize>() {
        Ok(value) if value > 0 => Ok(value),
        _ => Err(format!(
            "{key} must be a positive integer (got {raw:?})"
        )),
    }
}

fn parse_bool(
    lookup: &impl Fn(&str) -> Option<String>,
    key: &str,
    default: bool,
) -> Result<bool, String> {
    let Some(raw) = env_value(lookup, key) else {
        return Ok(default);
    };
    match raw.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(format!("{key} must be true or false (got {raw:?})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        move |key| map.get(key).cloned()
    }

    #[test]
    fn the_defaults_are_generous_for_lan_and_bounded_for_the_vps() {
        let limits = Limits::default();
        assert_eq!(limits.max_players_per_room, 8);
        assert_eq!(limits.max_rooms, 64);
        assert_eq!(limits.max_connections, 128);
        assert_eq!(limits.max_connections_per_ip, 16);
        assert_eq!(limits.hello_timeout, Duration::from_secs(10));
        assert_eq!(limits.idle_timeout, Duration::from_secs(120));
        assert!(!limits.trust_proxy);
    }

    #[test]
    fn every_limit_can_be_set_from_the_environment() {
        let limits = Limits::from_lookup(lookup(&[
            (ENV_MAX_PLAYERS, "4"),
            (ENV_MAX_ROOMS, "12"),
            (ENV_MAX_CONNECTIONS, "40"),
            (ENV_MAX_CONNECTIONS_PER_IP, "6"),
            (ENV_HELLO_TIMEOUT_SECS, "3"),
            (ENV_IDLE_TIMEOUT_SECS, "45"),
            (ENV_TRUST_PROXY, "1"),
        ]))
        .expect("valid overrides");
        assert_eq!(limits.max_players_per_room, 4);
        assert_eq!(limits.max_rooms, 12);
        assert_eq!(limits.max_connections, 40);
        assert_eq!(limits.max_connections_per_ip, 6);
        assert_eq!(limits.hello_timeout, Duration::from_secs(3));
        assert_eq!(limits.idle_timeout, Duration::from_secs(45));
        assert!(limits.trust_proxy);
    }

    #[test]
    fn missing_or_empty_variables_keep_the_defaults() {
        let limits = Limits::from_lookup(lookup(&[
            (ENV_MAX_PLAYERS, ""),
            (ENV_TRUST_PROXY, "  "),
        ]))
        .expect("defaults");
        assert_eq!(limits, Limits::default());
    }

    #[test]
    fn invalid_values_name_the_variable_and_are_refused() {
        for (key, value) in [
            (ENV_MAX_PLAYERS, "many"),
            (ENV_MAX_ROOMS, "0"),
            (ENV_MAX_CONNECTIONS, "-1"),
            (ENV_MAX_CONNECTIONS_PER_IP, "1.5"),
            (ENV_HELLO_TIMEOUT_SECS, "ten"),
            (ENV_IDLE_TIMEOUT_SECS, "0"),
            (ENV_TRUST_PROXY, "sometimes"),
        ] {
            let err = Limits::from_lookup(lookup(&[(key, value)])).unwrap_err();
            assert!(err.contains(key), "{key}: {err}");
        }
    }

    #[test]
    fn the_proxy_flag_accepts_true_and_false_spellings() {
        for value in ["1", "true", "TRUE", "yes", "on"] {
            assert!(
                Limits::from_lookup(lookup(&[(ENV_TRUST_PROXY, value)]))
                    .expect(value)
                    .trust_proxy,
                "{value}"
            );
        }
        for value in ["0", "false", "no", "off"] {
            assert!(
                !Limits::from_lookup(lookup(&[(ENV_TRUST_PROXY, value)]))
                    .expect(value)
                    .trust_proxy,
                "{value}"
            );
        }
    }

    #[test]
    fn the_socket_address_wins_unless_the_proxy_is_trusted() {
        let peer: IpAddr = "192.0.2.10".parse().expect("ip");
        let limits = Limits::default();
        assert_eq!(
            limits.client_ip(
                peer,
                Some("203.0.113.5"),
                Some("198.51.100.7, 10.0.0.1")
            ),
            peer,
            "spoofed headers are ignored when the relay is not behind a trusted proxy"
        );

        let trusted = Limits {
            trust_proxy: true,
            ..Limits::default()
        };
        assert_eq!(
            trusted.client_ip(peer, Some("203.0.113.5"), Some("198.51.100.7")),
            "203.0.113.5".parse::<IpAddr>().expect("ip"),
            "CF-Connecting-IP is preferred"
        );
        assert_eq!(
            trusted.client_ip(peer, None, Some("198.51.100.7, 10.0.0.1")),
            "198.51.100.7".parse::<IpAddr>().expect("ip"),
            "the first X-Forwarded-For entry is the client"
        );
    }

    #[test]
    fn unreadable_or_missing_proxy_headers_fall_back_to_the_socket_address() {
        let peer: IpAddr = "192.0.2.10".parse().expect("ip");
        let trusted = Limits {
            trust_proxy: true,
            ..Limits::default()
        };
        assert_eq!(trusted.client_ip(peer, None, None), peer);
        assert_eq!(trusted.client_ip(peer, Some("not-an-ip"), None), peer);
        assert_eq!(trusted.client_ip(peer, None, Some("nope, 10.0.0.1")), peer);
        assert_eq!(
            trusted.client_ip(peer, None, Some("2001:db8::1, 10.0.0.1")),
            "2001:db8::1".parse::<IpAddr>().expect("ip")
        );
    }
}
