//! Hosting the relay from inside the app: one background thread, one tokio runtime.

use std::net::{Ipv4Addr, TcpListener};
use std::sync::mpsc;
use std::time::Duration;

/// Host the relay on `0.0.0.0:port` (`0` lets the system pick one) and return the bound port.
///
/// The port is bound before this returns, so a busy port is reported while the
/// launcher window is still open instead of failing once it is gone.
pub fn start(port: u16) -> Result<u16, String> {
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).map_err(|err| {
        format!("Port {port} is busy ({err}). Stop whatever is using it and try again.")
    })?;
    let bound = listener
        .local_addr()
        .map_err(|err| format!("Cannot use port {port}: {err}"))?
        .port();
    listener
        .set_nonblocking(true)
        .map_err(|err| format!("Cannot use port {port}: {err}"))?;

    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("ryu-relay".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    let _ = tx.send(Err(format!("Cannot start the relay: {err}")));
                    return;
                }
            };
            runtime.block_on(async move {
                match tokio::net::TcpListener::from_std(listener) {
                    Ok(listener) => {
                        let _ = tx.send(Ok(()));
                        if let Err(err) = ryu_relay::server::serve_listener(listener).await {
                            eprintln!("ryu: relay stopped: {err}");
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(format!("Cannot start the relay: {err}")));
                    }
                }
            });
        })
        .map_err(|err| format!("Cannot start the relay thread: {err}"))?;

    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => Ok(bound),
        Ok(Err(err)) => Err(err),
        Err(_) => Err("The relay did not start in time.".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn hosting_starts_the_relay_and_serves_the_page() {
        // Port 0: the kernel picks one and `start` keeps it bound, so no other test can take it.
        let port = start(0).expect("the relay starts");
        assert_ne!(port, 0, "start reports the port it bound");

        let mut stream =
            std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect to the relay");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        stream
            .write_all(b"GET /?room=boundless HTTP/1.0\r\nHost: localhost\r\n\r\n")
            .expect("request");

        let mut response = String::new();
        stream.read_to_string(&mut response).expect("read");
        assert!(
            response.starts_with("HTTP/1.") && response.contains("200 OK"),
            "unexpected response: {response}"
        );
        assert!(
            response.contains("<!doctype html>"),
            "the page is served: {response}"
        );
    }

    #[test]
    fn a_busy_port_is_reported_with_a_clear_message() {
        let busy = TcpListener::bind(("0.0.0.0", 0)).expect("busy port");
        let port = busy.local_addr().expect("addr").port();
        let message = start(port).expect_err("the port is taken");
        assert!(message.contains("busy"), "{message}");
        assert!(message.contains(&port.to_string()), "{message}");
    }

    #[test]
    fn a_websocket_hello_is_answered_without_the_timer_panicking() {
        let port = start(0).expect("the relay starts");
        let (mut ws, _) =
            tungstenite::connect(format!("ws://127.0.0.1:{port}/ws")).expect("websocket connect");
        if let tungstenite::stream::MaybeTlsStream::Plain(tcp) = ws.get_mut() {
            tcp.set_read_timeout(Some(Duration::from_secs(5))).expect("timeout");
        }
        ws.send(tungstenite::Message::Text(
            r#"{"type":"hello","room":"boundless","player":"Ana"}"#.into(),
        ))
        .expect("hello");
        let reply = ws.read().expect("the relay answers the hello");
        let text = reply.into_text().expect("a text reply");
        assert!(text.contains("snapshot") || text.contains("presence"), "unexpected reply: {text}");
    }

}
