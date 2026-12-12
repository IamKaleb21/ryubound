//! `ryu-relay [--bind 0.0.0.0:7878]`: serve the live team page and the WebSocket.

use std::sync::Arc;

use ryu_relay::server::{self, Shared};

const DEFAULT_BIND: &str = "0.0.0.0:7878";
const USAGE: &str = "\
usage: ryu-relay [--bind <addr>]

  --bind <addr>   address to listen on (default 0.0.0.0:7878)
  -h, --help      print this help

The relay serves the live team page at /?room=<id> and the WebSocket at /ws.";

#[tokio::main]
async fn main() {
    let bind = match parse_args(std::env::args().skip(1)) {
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

    if let Err(err) = serve(&bind).await {
        eprintln!("ryu-relay: {err}");
        std::process::exit(1);
    }
}

async fn serve(bind: &str) -> Result<(), Box<dyn std::error::Error>> {
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let addr = listener.local_addr()?;
    let port = addr.port();

    println!("ryu-relay: page      http://localhost:{port}/?room=main");
    println!("ryu-relay: websocket ws://localhost:{port}/ws");
    println!("ryu-relay: listening on {bind}");

    axum::serve(listener, server::app(Arc::new(Shared::new())))
        .with_graceful_shutdown(shutdown())
        .await?;
    println!("ryu-relay: stopped");
    Ok(())
}

async fn shutdown() {
    let _ = tokio::signal::ctrl_c().await;
}

/// `Ok(None)` means the caller asked for help.
fn parse_args(args: impl Iterator<Item = String>) -> Result<Option<String>, String> {
    let mut bind = DEFAULT_BIND.to_string();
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
