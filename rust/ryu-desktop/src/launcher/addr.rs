//! What the player types in "Join", normalized to the relay's WebSocket URL.

/// The relay's default port for plain `ws://` (LAN play).
pub const DEFAULT_PORT: u16 = 7878;

/// The default port for `wss://` (a public relay behind HTTPS).
pub const DEFAULT_TLS_PORT: u16 = 443;

/// A normalized relay address: the WebSocket URL and the Teams page on the same host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayAddr {
    /// `ws://host:port/ws` or `wss://host/ws` (or `wss://host:port/ws`).
    pub url: String,
    /// `http://host:port/?room=<code>` or `https://host/?room=<code>`.
    pub page: String,
}

/// Parse a friend's address: `host`, `host:port`, `ws://host/ws` or `wss://host`.
///
/// The result always points at the `/ws` endpoint and the default port when none is given
/// (`7878` for `ws://` and a bare host, `443` for `wss://`). `room` is the room code the page URL
/// opens.
pub fn parse(input: &str, room: &str) -> Result<RelayAddr, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Enter the address your friend gave you.".to_string());
    }
    let (scheme, rest, default_port) = match input.split_once("://") {
        Some((scheme, rest)) => {
            let scheme = scheme.to_ascii_lowercase();
            match scheme.as_str() {
                "ws" => ("ws", rest, DEFAULT_PORT),
                "wss" => ("wss", rest, DEFAULT_TLS_PORT),
                _ => return Err("Only ws:// and wss:// addresses are supported.".to_string()),
            }
        }
        None => ("ws", input, DEFAULT_PORT),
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
                "" => default_port,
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
            None => (authority.to_string(), default_port),
        },
    };
    if host.is_empty() {
        return Err("Enter the address your friend gave you.".to_string());
    }
    Ok(RelayAddr {
        url: ws_url(scheme, &host, port),
        page: page_url(scheme, &host, port, room),
    })
}

fn ws_url(scheme: &str, host: &str, port: u16) -> String {
    if scheme == "wss" && port == DEFAULT_TLS_PORT {
        format!("wss://{host}/ws")
    } else {
        format!("{scheme}://{host}:{port}/ws")
    }
}

fn page_url(scheme: &str, host: &str, port: u16, room: &str) -> String {
    if scheme == "wss" {
        if port == DEFAULT_TLS_PORT {
            format!("https://{host}/?room={room}")
        } else {
            format!("https://{host}:{port}/?room={room}")
        }
    } else {
        format!("http://{host}:{port}/?room={room}")
    }
}

/// The Teams page URL for a locally hosted relay on `host` and `port`.
pub fn page(host: &str, port: u16, room: &str) -> String {
    page_url("ws", host, port, room)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_host_gets_the_default_port_and_the_ws_path() {
        let addr = parse("192.168.1.5", "boundless").expect("parse");
        assert_eq!(addr.url, "ws://192.168.1.5:7878/ws");
        assert_eq!(addr.page, "http://192.168.1.5:7878/?room=boundless");
    }

    #[test]
    fn a_host_and_port_are_kept() {
        let addr = parse("example.com:9000", "boundless").expect("parse");
        assert_eq!(addr.url, "ws://example.com:9000/ws");
        assert_eq!(addr.page, "http://example.com:9000/?room=boundless");
    }

    #[test]
    fn a_full_ws_url_is_kept_and_completed() {
        assert_eq!(
            parse("ws://lan.local/ws", "boundless").expect("parse").url,
            "ws://lan.local:7878/ws"
        );
        assert_eq!(
            parse("ws://lan.local:7878/ws", "boundless").expect("parse").url,
            "ws://lan.local:7878/ws"
        );
    }

    #[test]
    fn a_wss_url_defaults_to_the_https_port() {
        let bare = parse("wss://relay.example.com", "K7Q2M9X4").expect("parse");
        assert_eq!(bare.url, "wss://relay.example.com/ws");
        assert_eq!(bare.page, "https://relay.example.com/?room=K7Q2M9X4");
        let slash = parse("wss://relay.example.com/", "K7Q2M9X4").expect("parse");
        assert_eq!(slash.url, "wss://relay.example.com/ws");
        let custom = parse("wss://relay.example.com:8443/ws", "boundless").expect("parse");
        assert_eq!(custom.url, "wss://relay.example.com:8443/ws");
        assert_eq!(custom.page, "https://relay.example.com:8443/?room=boundless");
    }

    #[test]
    fn the_page_uses_the_room_code() {
        let addr = parse("192.168.1.5", "K7Q2M9X4RT8P").expect("parse");
        assert_eq!(addr.page, "http://192.168.1.5:7878/?room=K7Q2M9X4RT8P");
        assert_eq!(
            page("localhost", 7878, "K7Q2M9X4RT8P"),
            "http://localhost:7878/?room=K7Q2M9X4RT8P"
        );
    }

    #[test]
    fn a_scheme_less_url_with_the_ws_path_is_accepted() {
        assert_eq!(
            parse("192.168.1.5:7878/ws", "boundless")
                .expect("parse")
                .url,
            "ws://192.168.1.5:7878/ws"
        );
    }

    #[test]
    fn surrounding_spaces_are_ignored() {
        assert_eq!(
            parse("  192.168.1.5  ", "boundless").expect("parse").url,
            "ws://192.168.1.5:7878/ws"
        );
    }

    #[test]
    fn empty_input_is_refused() {
        assert!(parse("   ", "boundless").is_err());
    }

    #[test]
    fn other_schemes_are_refused() {
        assert!(parse("http://example.com", "boundless").is_err());
        assert!(parse("https://example.com", "boundless").is_err());
    }

    #[test]
    fn a_non_numeric_port_is_refused() {
        assert!(parse("example.com:abc", "boundless").is_err());
        assert!(parse("example.com:99999", "boundless").is_err());
    }

    #[test]
    fn another_path_is_refused() {
        assert!(parse("ws://example.com/other", "boundless").is_err());
        assert!(parse("example.com/other", "boundless").is_err());
    }

    #[test]
    fn a_bracketed_ipv6_host_is_kept() {
        assert_eq!(
            parse("[::1]:7878/ws", "boundless").expect("parse").url,
            "ws://[::1]:7878/ws"
        );
        assert_eq!(
            parse("[::1]", "boundless").expect("parse").url,
            "ws://[::1]:7878/ws"
        );
    }
}
