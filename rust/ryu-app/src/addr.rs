//! What the player types in "Join", normalized to the relay's WebSocket URL.

/// The relay's default port.
pub const DEFAULT_PORT: u16 = 7878;

/// The room every Boundless session uses, so nobody has to coordinate it.
pub const ROOM: &str = "boundless";

/// A normalized relay address: the WebSocket URL and the Teams page on the same host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayAddr {
    /// `ws://host:port/ws` or `wss://host:port/ws`.
    pub url: String,
    /// `http://host:port/?room=boundless`.
    pub page: String,
}

/// Parse a friend's address: `host`, `host:port`, `ws://host/ws` or `wss://host`.
///
/// The result always points at the `/ws` endpoint and the default port when none is given.
pub fn parse(input: &str) -> Result<RelayAddr, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Enter the address your friend gave you.".to_string());
    }
    let (scheme, rest) = match input.split_once("://") {
        Some((scheme, rest)) => {
            let scheme = scheme.to_ascii_lowercase();
            if scheme != "ws" && scheme != "wss" {
                return Err("Only ws:// and wss:// addresses are supported.".to_string());
            }
            (scheme, rest)
        }
        None => ("ws".to_string(), input),
    };
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, format!("/{path}")),
        None => (rest, String::new()),
    };
    if !matches!(path.as_str(), "" | "/" | "/ws") {
        return Err("The address must end in /ws.".to_string());
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(after) => {
            let (host, rest) = after
                .split_once(']')
                .ok_or_else(|| "The address is not valid.".to_string())?;
            let host = format!("[{host}]");
            let port = match rest {
                "" => DEFAULT_PORT,
                rest => rest
                    .strip_prefix(':')
                    .ok_or_else(|| "The address is not valid.".to_string())?
                    .parse::<u16>()
                    .map_err(|_| "Port must be a number.".to_string())?,
            };
            (host, port)
        }
        None => match authority.rsplit_once(':') {
            Some((host, port)) => (
                host.to_string(),
                port.parse::<u16>()
                    .map_err(|_| "Port must be a number.".to_string())?,
            ),
            None => (authority.to_string(), DEFAULT_PORT),
        },
    };
    if host.is_empty() {
        return Err("Enter the address your friend gave you.".to_string());
    }
    Ok(RelayAddr {
        url: format!("{scheme}://{host}:{port}/ws"),
        page: page(&host, port),
    })
}

/// The Teams page URL for `host` on `port`.
pub fn page(host: &str, port: u16) -> String {
    format!("http://{host}:{port}/?room={ROOM}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_host_gets_the_default_port_and_the_ws_path() {
        let addr = parse("192.168.1.5").expect("parse");
        assert_eq!(addr.url, "ws://192.168.1.5:7878/ws");
        assert_eq!(addr.page, "http://192.168.1.5:7878/?room=boundless");
    }

    #[test]
    fn a_host_and_port_are_kept() {
        let addr = parse("example.com:9000").expect("parse");
        assert_eq!(addr.url, "ws://example.com:9000/ws");
        assert_eq!(addr.page, "http://example.com:9000/?room=boundless");
    }

    #[test]
    fn a_full_ws_url_is_kept_and_completed() {
        assert_eq!(
            parse("ws://lan.local/ws").expect("parse").url,
            "ws://lan.local:7878/ws"
        );
        assert_eq!(
            parse("ws://lan.local:7878/ws").expect("parse").url,
            "ws://lan.local:7878/ws"
        );
        assert_eq!(
            parse("wss://relay.example.com").expect("parse").url,
            "wss://relay.example.com:7878/ws"
        );
        assert_eq!(
            parse("wss://relay.example.com/").expect("parse").url,
            "wss://relay.example.com:7878/ws"
        );
    }

    #[test]
    fn a_scheme_less_url_with_the_ws_path_is_accepted() {
        assert_eq!(
            parse("192.168.1.5:7878/ws").expect("parse").url,
            "ws://192.168.1.5:7878/ws"
        );
    }

    #[test]
    fn surrounding_spaces_are_ignored() {
        assert_eq!(
            parse("  192.168.1.5  ").expect("parse").url,
            "ws://192.168.1.5:7878/ws"
        );
    }

    #[test]
    fn empty_input_is_refused() {
        assert!(parse("   ").is_err());
    }

    #[test]
    fn other_schemes_are_refused() {
        assert!(parse("http://example.com").is_err());
        assert!(parse("https://example.com").is_err());
    }

    #[test]
    fn a_non_numeric_port_is_refused() {
        assert!(parse("example.com:abc").is_err());
        assert!(parse("example.com:99999").is_err());
    }

    #[test]
    fn another_path_is_refused() {
        assert!(parse("ws://example.com/other").is_err());
        assert!(parse("example.com/other").is_err());
    }

    #[test]
    fn a_bracketed_ipv6_host_is_kept() {
        assert_eq!(
            parse("[::1]:7878/ws").expect("parse").url,
            "ws://[::1]:7878/ws"
        );
        assert_eq!(parse("[::1]").expect("parse").url, "ws://[::1]:7878/ws");
    }
}
