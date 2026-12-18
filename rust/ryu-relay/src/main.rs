//! `ryu-relay [--bind 0.0.0.0:7878]`: serve the live team page and the WebSocket.

use std::net::SocketAddr;

use ryu_relay::server;

const DEFAULT_BIND: &str = "0.0.0.0:7878";
const USAGE: &str = "\
usage: ryu-relay [--bind <addr>]

  --bind <addr>   address to listen on (default 0.0.0.0:7878, or $RYU_RELAY_BIND)
  -h, --help      print this help

Limits are read from the environment (defaults):
  RYU_RELAY_MAX_PLAYERS (8)               players per room
  RYU_RELAY_MAX_ROOMS (64)                active rooms at once
  RYU_RELAY_MAX_CONNECTIONS (128)         concurrent connections overall
  RYU_RELAY_MAX_CONNECTIONS_PER_IP (16)   concurrent connections per client IP
  RYU_RELAY_HELLO_TIMEOUT_SECS (10)       seconds a new socket has to send hello
  RYU_RELAY_IDLE_TIMEOUT_SECS (120)       seconds a joined connection may stay silent
  RYU_RELAY_TRUST_PROXY (false)           trust CF-Connecting-IP / X-Forwarded-For

The relay serves the live team page at /?room=<id> and the WebSocket at /ws.";

#[tokio::main]
async fn main() {
    let default_bind = std::env::var("RYU_RELAY_BIND")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_BIND.to_string());
    let bind = match parse_args_with_default(std::env::args().skip(1), &default_bind) {
        Ok(Some(bind)) => bind,
        Ok(None) => {
            println!("{USAGE}");
            return;
        }
        Err(err) => {
            eprintln!("ryu-relay: {err}\n\n{USAGE}");
            std::process::exit(2);
        }
    };

    let addr = match resolve(&bind) {
        Ok(addr) => addr,
        Err(err) => {
            eprintln!("ryu-relay: {err}");
            std::process::exit(2);
        }
    };

    let limits = match ryu_relay::limits::Limits::from_env() {
        Ok(limits) => limits,
        Err(err) => {
            eprintln!("ryu-relay: {err}");
            std::process::exit(2);
        }
    };

    if let Err(err) = server::serve_with(addr, limits).await {
        eprintln!("ryu-relay: {err}");
        std::process::exit(1);
    }
}

/// `bind` as a socket address; a host name is resolved the usual way.
fn resolve(bind: &str) -> Result<SocketAddr, String> {
    use std::net::ToSocketAddrs;
    bind.to_socket_addrs()
        .map_err(|err| format!("{bind}: {err}"))?
        .next()
        .ok_or_else(|| format!("{bind}: no address"))
}

/// `Ok(None)` means the caller asked for help.
#[cfg(test)]
fn parse_args(args: impl Iterator<Item = String>) -> Result<Option<String>, String> {
    parse_args_with_default(args, DEFAULT_BIND)
}

/// `parse_args` with the default bind when no `--bind` is given (`$RYU_RELAY_BIND` or the built-in).
fn parse_args_with_default(
    args: impl Iterator<Item = String>,
    default_bind: &str,
) -> Result<Option<String>, String> {
    let mut bind = default_bind.to_string();
    let mut args = args;

    while let Some(arg) = args.next() {
        if arg == "-h" || arg == "--help" {
            return Ok(None);
        } else if let Some(value) = arg.strip_prefix("--bind=") {
            if value.is_empty() {
                return Err("--bind needs an address".to_string());
            }
            bind = value.to_string();
        } else if arg == "--bind" {
            match args.next() {
                Some(value) if !value.is_empty() => bind = value,
                _ => return Err("--bind needs an address".to_string()),
            }
        } else {
            return Err(format!("unexpected argument: {arg}"));
        }
    }

    Ok(Some(bind))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> std::vec::IntoIter<String> {
        list.iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn defaults_to_the_documented_bind() {
        assert_eq!(parse_args(args(&[])), Ok(Some(DEFAULT_BIND.to_string())));
    }

    #[test]
    fn an_environment_default_bind_is_used_without_a_flag() {
        assert_eq!(
            parse_args_with_default(args(&[]), "127.0.0.1:7000"),
            Ok(Some("127.0.0.1:7000".to_string()))
        );
        assert_eq!(
            parse_args_with_default(args(&["--bind", "127.0.0.1:9000"]), "127.0.0.1:7000"),
            Ok(Some("127.0.0.1:9000".to_string()))
        );
    }

    #[test]
    fn accepts_a_bind_with_a_space() {
        assert_eq!(
            parse_args(args(&["--bind", "127.0.0.1:9000"])),
            Ok(Some("127.0.0.1:9000".to_string()))
        );
    }

    #[test]
    fn accepts_a_bind_with_equals() {
        assert_eq!(
            parse_args(args(&["--bind=127.0.0.1:9000"])),
            Ok(Some("127.0.0.1:9000".to_string()))
        );
    }

    #[test]
    fn help_is_reported_without_a_bind() {
        for flag in ["-h", "--help"] {
            assert_eq!(parse_args(args(&[flag])), Ok(None), "{flag}");
        }
    }

    #[test]
    fn rejects_unknown_flags_and_a_missing_bind_value() {
        assert!(parse_args(args(&["--port", "1"])).is_err());
        assert!(parse_args(args(&["--bind"])).is_err());
        assert!(parse_args(args(&["--bind="])).is_err());
    }
}
