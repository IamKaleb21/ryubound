//! End-to-end behaviour of the relay over real WebSockets.

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use ryu_relay::server::Shared;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Relay {
    addr: std::net::SocketAddr,
    task: JoinHandle<()>,
}

impl Relay {
    async fn start() -> Self {
        let state = Arc::new(Shared::new());
        let app = ryu_relay::server::app(state);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        Self { addr, task }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn connect(relay: &Relay, query: &str) -> Ws {
    let url = format!("ws://{}/ws{query}", relay.addr);
    tokio_tungstenite::connect_async(url)
        .await
        .expect("websocket handshake")
        .0
}

async fn send(ws: &mut Ws, text: &str) {
    ws.send(Message::text(text)).await.expect("send");
}

async fn next_json(ws: &mut Ws) -> Value {
    loop {
        let message = timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("a message before the timeout")
            .expect("the stream is open")
            .expect("a websocket message");
        match message {
            Message::Text(text) => {
                return serde_json::from_str(text.as_str()).expect("relay sends JSON");
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected message: {other:?}"),
        }
    }
}

async fn next_kind(ws: &mut Ws, kind: &str) -> Value {
    let message = next_json(ws).await;
    assert_eq!(message["type"], kind, "unexpected message: {message}");
    message
}

#[tokio::test]
async fn second_players_state_reaches_the_first() {
    let relay = Relay::start().await;

    let mut ana = connect(&relay, "").await;
    send(
        &mut ana,
        r#"{"type":"hello","room":"room-1","player":"ana"}"#,
    )
    .await;
    assert_eq!(
        next_kind(&mut ana, "presence").await,
        json!({"type": "presence", "room": "room-1", "online": ["ana"]})
    );
    next_kind(&mut ana, "snapshot").await;

    let mut beto = connect(&relay, "").await;
    send(
        &mut beto,
        r#"{"type":"hello","room":"room-1","player":"beto"}"#,
    )
    .await;
    assert_eq!(
        next_kind(&mut beto, "presence").await,
        json!({"type": "presence", "room": "room-1", "online": ["ana", "beto"]})
    );
    next_kind(&mut beto, "snapshot").await;
    assert_eq!(
        next_kind(&mut ana, "presence").await["online"],
        json!(["ana", "beto"])
    );

    send(
        &mut ana,
        r#"{"type":"state","zone":"Nacrene City","badges":3,"party":[{"species":"Pikachu","nickname":"Sparky","level":12,"hp":30,"maxHp":35,"dead":false}]}"#,
    )
    .await;

    for ws in [&mut ana, &mut beto] {
        let snapshot = next_kind(ws, "snapshot").await;
        assert_eq!(snapshot["room"], "room-1");
        assert_eq!(snapshot["players"]["ana"]["zone"], "Nacrene City");
        assert_eq!(
            snapshot["players"]["ana"]["party"][0],
            json!({"species": "Pikachu", "nickname": "Sparky", "level": 12, "hp": 30, "maxHp": 35, "dead": false})
        );
    }
}

#[tokio::test]
async fn errors_are_reported_and_keep_the_connection_open() {
    let relay = Relay::start().await;
    let mut client = connect(&relay, "").await;

    send(&mut client, r#"{"type":"state","zone":"nowhere"}"#).await;
    let error = next_kind(&mut client, "error").await;
    assert!(
        error["message"]
            .as_str()
            .expect("message")
            .contains("hello"),
        "unexpected error: {error}"
    );

    send(&mut client, "this is not json").await;
    next_kind(&mut client, "error").await;

    send(
        &mut client,
        r#"{"type":"hello","room":"room-1","player":"ana"}"#,
    )
    .await;
    next_kind(&mut client, "presence").await;
    next_kind(&mut client, "snapshot").await;

    send(&mut client, r#"{"type":"state","zone":"Nacrene City"}"#).await;
    let snapshot = next_kind(&mut client, "snapshot").await;
    assert_eq!(snapshot["players"]["ana"]["zone"], "Nacrene City");
}

#[tokio::test]
async fn a_viewer_receives_snapshots_from_the_room() {
    let relay = Relay::start().await;

    let mut player = connect(&relay, "").await;
    send(
        &mut player,
        r#"{"type":"hello","room":"room-1","player":"ana"}"#,
    )
    .await;
    next_kind(&mut player, "presence").await;
    next_kind(&mut player, "snapshot").await;

    let mut viewer = connect(&relay, "?room=room-1").await;
    send(&mut viewer, r#"{"type":"hello","room":"room-1"}"#).await;
    let presence = next_kind(&mut viewer, "presence").await;
    assert_eq!(
        presence["online"],
        json!(["ana"]),
        "a page opened later sees who is online"
    );
    let snapshot = next_kind(&mut viewer, "snapshot").await;
    assert_eq!(snapshot["players"], json!({}));

    send(&mut player, r#"{"type":"state","zone":"Route 3"}"#).await;
    let snapshot = next_kind(&mut viewer, "snapshot").await;
    assert_eq!(snapshot["players"]["ana"]["zone"], "Route 3");
}

#[tokio::test]
async fn addressed_message_reaches_every_live_connection_of_the_target_only() {
    let relay = Relay::start().await;

    let mut ana = connect(&relay, "").await;
    send(
        &mut ana,
        r#"{"type":"hello","room":"room-1","player":"ana"}"#,
    )
    .await;
    next_kind(&mut ana, "presence").await;
    next_kind(&mut ana, "snapshot").await;

    let mut beto = connect(&relay, "").await;
    send(
        &mut beto,
        r#"{"type":"hello","room":"room-1","player":"beto"}"#,
    )
    .await;
    next_kind(&mut beto, "presence").await;
    next_kind(&mut beto, "snapshot").await;
    next_kind(&mut ana, "presence").await;

    // A second live connection of beto (a reconnect overlapping the old socket).
    let mut beto_second = connect(&relay, "").await;
    send(
        &mut beto_second,
        r#"{"type":"hello","room":"room-1","player":"beto"}"#,
    )
    .await;
    next_kind(&mut beto_second, "presence").await;
    next_kind(&mut beto_second, "snapshot").await;

    let mut viewer = connect(&relay, "").await;
    send(&mut viewer, r#"{"type":"hello","room":"room-1"}"#).await;
    next_kind(&mut viewer, "presence").await;
    next_kind(&mut viewer, "snapshot").await;

    send(
        &mut ana,
        r#"{"type":"to","player":"beto","body":{"offer":7,"slot":2}}"#,
    )
    .await;

    let expected = json!({"type": "from", "player": "ana", "body": {"offer": 7, "slot": 2}});
    assert_eq!(next_kind(&mut beto, "from").await, expected);
    assert_eq!(next_kind(&mut beto_second, "from").await, expected);

    // Nobody else saw the addressed message: the next thing ana and the
    // viewer hear is the snapshot of the state that follows.
    send(&mut ana, r#"{"type":"state","zone":"Route 3"}"#).await;
    assert_eq!(next_kind(&mut ana, "snapshot").await["players"]["ana"]["zone"], "Route 3");
    assert_eq!(
        next_kind(&mut viewer, "snapshot").await["players"]["ana"]["zone"],
        "Route 3"
    );
    next_kind(&mut beto, "snapshot").await;
    next_kind(&mut beto_second, "snapshot").await;

    send(
        &mut ana,
        r#"{"type":"to","player":"ghost","body":{"offer":9}}"#,
    )
    .await;
    assert_eq!(
        next_kind(&mut ana, "undelivered").await,
        json!({"type": "undelivered", "player": "ghost", "body": {"offer": 9}})
    );

    send(
        &mut ana,
        r#"{"type":"to","player":"ana","body":{"offer":1}}"#,
    )
    .await;
    let error = next_kind(&mut ana, "error").await;
    assert!(
        error["message"].as_str().expect("message").contains("yourself"),
        "unexpected error: {error}"
    );
}

#[tokio::test]
async fn pos_reaches_every_other_live_connection_of_the_room_only() {
    let relay = Relay::start().await;

    let mut ana = connect(&relay, "").await;
    send(
        &mut ana,
        r#"{"type":"hello","room":"room-1","player":"ana"}"#,
    )
    .await;
    next_kind(&mut ana, "presence").await;
    next_kind(&mut ana, "snapshot").await;

    let mut beto = connect(&relay, "").await;
    send(
        &mut beto,
        r#"{"type":"hello","room":"room-1","player":"beto"}"#,
    )
    .await;
    next_kind(&mut beto, "presence").await;
    next_kind(&mut beto, "snapshot").await;
    next_kind(&mut ana, "presence").await;

    let mut viewer = connect(&relay, "?room=room-1").await;
    send(&mut viewer, r#"{"type":"hello","room":"room-1"}"#).await;
    next_kind(&mut viewer, "presence").await;
    next_kind(&mut viewer, "snapshot").await;

    let mut carlos = connect(&relay, "").await;
    send(
        &mut carlos,
        r#"{"type":"hello","room":"room-2","player":"carlos"}"#,
    )
    .await;
    next_kind(&mut carlos, "presence").await;
    next_kind(&mut carlos, "snapshot").await;

    let pos = json!({"zone": 443, "x": 12.5, "y": 8.0, "facing": 1, "sprite": 240, "moving": true});
    send(
        &mut ana,
        &json!({"type": "pos", "player": "forged", "pos": pos}).to_string(),
    )
    .await;

    let expected = json!({"type": "pos", "player": "ana", "pos": pos});
    assert_eq!(next_kind(&mut beto, "pos").await, expected);
    assert_eq!(next_kind(&mut viewer, "pos").await, expected);

    // The sender is not echoed and the other room saw nothing: the next thing
    // ana hears is the snapshot of the state that follows, and carlos's next
    // message is its own room's snapshot.
    send(&mut ana, r#"{"type":"state","zone":"Route 3"}"#).await;
    assert_eq!(
        next_kind(&mut ana, "snapshot").await["players"]["ana"]["zone"],
        "Route 3"
    );
    next_kind(&mut beto, "snapshot").await;
    next_kind(&mut viewer, "snapshot").await;

    send(&mut carlos, r#"{"type":"state","zone":"Route 4"}"#).await;
    let snapshot = next_kind(&mut carlos, "snapshot").await;
    assert_eq!(snapshot["room"], "room-2");
    assert_eq!(snapshot["players"].as_object().expect("players").len(), 1);
}

#[tokio::test]
async fn the_page_is_served_at_the_root() {
    let relay = Relay::start().await;

    let mut stream = TcpStream::connect(relay.addr).await.expect("connect");
    stream
        .write_all(b"GET /?room=room-1 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .expect("write request");
    let mut response = String::new();
    stream.read_to_string(&mut response).await.expect("read");

    assert!(
        response.starts_with("HTTP/1.1 200"),
        "unexpected response: {response}"
    );
    assert!(
        response.to_lowercase().contains("<!doctype html"),
        "the page is not HTML: {response}"
    );
}

#[tokio::test]
async fn a_disconnected_player_stays_in_the_snapshot_as_offline() {
    let relay = Relay::start().await;

    let mut ana = connect(&relay, "").await;
    send(
        &mut ana,
        r#"{"type":"hello","room":"room-1","player":"ana"}"#,
    )
    .await;
    next_kind(&mut ana, "presence").await;
    next_kind(&mut ana, "snapshot").await;
    send(&mut ana, r#"{"type":"state","zone":"Nacrene City"}"#).await;
    next_kind(&mut ana, "snapshot").await;

    let mut beto = connect(&relay, "").await;
    send(
        &mut beto,
        r#"{"type":"hello","room":"room-1","player":"beto"}"#,
    )
    .await;
    next_kind(&mut beto, "presence").await;
    let joined = next_kind(&mut beto, "snapshot").await;
    assert_eq!(joined["players"]["ana"]["zone"], "Nacrene City");

    drop(ana);
    assert_eq!(
        next_kind(&mut beto, "presence").await["online"],
        json!(["beto"]),
        "ana went offline"
    );

    let mut viewer = connect(&relay, "").await;
    send(&mut viewer, r#"{"type":"hello","room":"room-1"}"#).await;
    let presence = next_kind(&mut viewer, "presence").await;
    assert_eq!(
        presence["online"],
        json!(["beto"]),
        "ana left, beto is still connected"
    );
    let snapshot = next_kind(&mut viewer, "snapshot").await;
    assert_eq!(
        snapshot["players"],
        json!({"ana": {"type": "state", "zone": "Nacrene City"}}),
        "state survives the disconnect"
    );
}
