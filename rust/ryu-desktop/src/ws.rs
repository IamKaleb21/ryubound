//! The frame transport, souldew-style: the page opens a binary WebSocket to `127.0.0.1` on an
//! ephemeral port, with a token in the URL, and the backend writes one binary message per frame.
//!
//! souldew holds its host back with a byte ACK from the page. Here the mailbox is one frame deep
//! ([`Hub`]), which is the same "never queue more than a picture" rule with a counter attached:
//! everything the sink cannot take shows up as a dropped frame instead of a growing queue.

use std::io;
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::{Message, accept_hdr};

use crate::hub::{Event, Hub};

/// How long the write loop waits for a frame before checking whether the run is over.
const POLL: Duration = Duration::from_millis(250);

/// The address the page must connect to.
#[derive(Debug, Clone)]
pub struct Server {
    pub port: u16,
    pub token: String,
}

impl Server {
    /// The URL the page opens: `ws://127.0.0.1:<port>/?token=<token>`.
    #[must_use]
    pub fn url(&self) -> String {
        format!("ws://127.0.0.1:{}/?token={}", self.port, self.token)
    }
}

/// Listen on an ephemeral loopback port and stream the hub's frames to the first page that
/// presents the token. A second connection is closed: one page, one transport.
pub fn start(hub: Arc<Hub>, running: Arc<AtomicBool>) -> io::Result<Server> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let token = random_token();
    let expected = token.clone();
    std::thread::Builder::new()
        .name("ryu-ws".into())
        .spawn(move || accept_loop(&listener, &hub, &running, &expected))
        .map_err(io::Error::other)?;
    Ok(Server { port, token })
}

fn accept_loop(listener: &TcpListener, hub: &Arc<Hub>, running: &Arc<AtomicBool>, token: &str) {
    // One page, one stream: the first connection that presents the token gets it and the loop ends,
    // so a second page can never steal frames from the one being measured.
    for stream in listener.incoming() {
        if !running.load(Ordering::Relaxed) {
            return;
        }
        let Ok(stream) = stream else { continue };
        let token = token.to_string();
        match accept_hdr(stream, |request: &Request, response: Response| {
            if query_value(request.uri().query().unwrap_or_default(), "token")
                .is_some_and(|given| given == token.as_str())
            {
                Ok(response)
            } else {
                Err(tungstenite::http::Response::builder()
                    .status(403)
                    .body(None)
                    .unwrap_or_else(|_| ErrorResponse::new(None)))
            }
        }) {
            Ok(socket) => {
                eprintln!("ws: page connected");
                hub.page_connected();
                write_frames(socket, hub, running);
                eprintln!("ws: page disconnected");
                return;
            }
            Err(err) => eprintln!("ws: handshake refused ({err})"),
        }
    }
}

/// Send every frame the hub publishes until the socket or the run ends, with the page's text
/// messages in between on the same socket (binary frames unchanged, text as JSON).
fn write_frames<T: std::io::Read + std::io::Write>(
    mut socket: tungstenite::WebSocket<T>,
    hub: &Hub,
    running: &AtomicBool,
) {
    while running.load(Ordering::Relaxed) {
        let Some(event) = hub.next_event(POLL) else {
            continue;
        };
        let message = match event {
            Event::Frame(frame) => Message::Binary(frame.encode().into()),
            Event::Text(text) => {
                eprintln!("ws: text {text}");
                Message::Text(text.into())
            }
        };
        if socket.send(message).is_err() {
            return;
        }
    }
}

/// One query parameter of a URL query string.
#[must_use]
fn query_value<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name == key).then_some(value)
    })
}

/// A 128-bit token from `/dev/urandom` (the loopback port alone keeps other local users out; the
/// token keeps another page in this browser from taking the stream).
fn random_token() -> String {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok()
    {
        return hex(&bytes);
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or(0);
    hex(&nanos.to_le_bytes())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_hex_and_not_repeated() {
        let first = random_token();
        assert_eq!(first.len(), 32);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, random_token(), "two tokens differ");
    }

    #[test]
    fn query_values_are_read_by_name() {
        assert_eq!(query_value("token=abc&x=1", "token"), Some("abc"));
        assert_eq!(query_value("x=1&token=abc", "token"), Some("abc"));
        assert_eq!(
            query_value("token=", "token"),
            Some(""),
            "an empty token is still a value"
        );
        assert_eq!(query_value("other=1", "token"), None);
        assert_eq!(query_value("", "token"), None);
    }

    #[test]
    fn the_url_carries_the_port_and_the_token() {
        let server = Server {
            port: 41234,
            token: "deadbeef".into(),
        };
        assert_eq!(server.url(), "ws://127.0.0.1:41234/?token=deadbeef");
    }

    #[test]
    fn a_page_gets_text_beside_the_frames_on_one_socket() {
        use crate::frame::{FORMAT_XRGB8888, Frame, HEADER_LEN, Header};

        let hub = Hub::new();
        let running = Arc::new(AtomicBool::new(true));
        let server = start(Arc::clone(&hub), Arc::clone(&running)).expect("ws server");
        let (mut socket, _) = tungstenite::connect(server.url()).expect("page connects");

        hub.publish_text(r#"{"type":"status","paused":false,"speed":1,"pad":null}"#.into());
        match socket.read().expect("a message") {
            Message::Text(text) => assert_eq!(
                text.as_str(),
                r#"{"type":"status","paused":false,"speed":1,"pad":null}"#
            ),
            other => panic!("expected the text first, got {other:?}"),
        }

        hub.publish(Frame {
            header: Header {
                index: 7,
                unix_ns: 0,
                width: 1,
                height: 1,
                format: FORMAT_XRGB8888,
            },
            pixels: vec![1, 2, 3, 4],
        });
        match socket.read().expect("a frame") {
            Message::Binary(bytes) => {
                assert_eq!(
                    bytes.len(),
                    HEADER_LEN + 4,
                    "the binary format is unchanged"
                );
                assert_eq!(&bytes[HEADER_LEN..], &[1, 2, 3, 4]);
            }
            other => panic!("expected a binary frame, got {other:?}"),
        }

        running.store(false, Ordering::Relaxed);
        hub.stop();
    }

    #[test]
    fn a_wrong_token_is_refused() {
        let hub = Hub::new();
        let running = Arc::new(AtomicBool::new(true));
        let server = start(Arc::clone(&hub), Arc::clone(&running)).expect("ws server");
        let wrong = format!("ws://127.0.0.1:{}/?token=nope", server.port);
        assert!(tungstenite::connect(wrong).is_err(), "403 for a bad token");
        running.store(false, Ordering::Relaxed);
        hub.stop();
    }
}
