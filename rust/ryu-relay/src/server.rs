//! axum plumbing: the static page, the `/ws` WebSocket and the room hub.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;

use crate::room::{Hub, Reply, error_text};

/// The live team page, embedded so the binary is self-contained.
pub const PAGE: &str = include_str!("../static/index.html");

/// State shared by every connection.
pub struct Shared {
    hub: Mutex<Hub>,
    peers: Mutex<HashMap<u64, Peer>>,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            hub: Mutex::new(Hub::new()),
            peers: Mutex::new(HashMap::new()),
        }
    }

    fn hub(&self) -> std::sync::MutexGuard<'_, Hub> {
        self.hub.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn peers(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Peer>> {
        self.peers.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}

struct Peer {
    room: String,
    tx: mpsc::UnboundedSender<String>,
}

/// Build the relay router. `state` is shared with every WebSocket task.
pub fn app(state: Arc<Shared>) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/ws", get(upgrade))
        .with_state(state)
}

async fn page() -> impl IntoResponse {
    Html(PAGE)
}

async fn upgrade(upgrade: WebSocketUpgrade, State(state): State<Arc<Shared>>) -> Response {
    upgrade
        .max_message_size(256 * 1024)
        .on_upgrade(move |socket| connection(socket, state))
}

async fn connection(socket: WebSocket, state: Arc<Shared>) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            if sink.send(Message::text(text)).await.is_err() {
                break;
            }
        }
    });

    let mut client = state.hub().connect();
    let own = tx.clone();

    while let Some(incoming) = stream.next().await {
        let Ok(message) = incoming else { break };
        let replies = match message {
            Message::Text(text) => {
                let mut hub = state.hub();
                let replies = hub.handle(&mut client, text.as_str());
                drop(hub);
                register(&state, &client, &tx);
                replies
            }
            Message::Binary(_) => vec![Reply::ToSender(error_text(
                "only text messages are supported",
            ))],
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) => continue,
        };
        deliver(&state, &own, replies);
    }

    state.peers().remove(&client.id);
    let replies = state.hub().leave(&client);
    deliver(&state, &own, replies);

    drop(own);
    writer.abort();
}

/// Keep the peer map in sync with the room the hub assigned to this connection.
fn register(state: &Shared, client: &crate::room::Client, tx: &mpsc::UnboundedSender<String>) {
    let Some(room) = &client.room else { return };
    let mut peers = state.peers();
    peers.entry(client.id).or_insert_with(|| Peer {
        room: room.clone(),
        tx: tx.clone(),
    });
}

fn deliver(state: &Shared, own: &mpsc::UnboundedSender<String>, replies: Vec<Reply>) {
    for reply in replies {
        match reply {
            Reply::ToSender(text) => {
                let _ = own.send(text);
            }
            Reply::ToRoom { room, text } => {
                let peers = state.peers();
                for peer in peers.values().filter(|peer| peer.room == room) {
                    let _ = peer.tx.send(text.clone());
                }
            }
        }
    }
}
