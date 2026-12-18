//! axum plumbing: the static page, the `/ws` WebSocket and the room hub.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout, timeout_at};

use crate::limits::Limits;
use crate::room::{Hub, Reply, error_text};

/// The live team page, embedded so the binary is self-contained.
pub const PAGE: &str = include_str!("../static/index.html");

/// State shared by every connection.
pub struct Shared {
    hub: Mutex<Hub>,
    peers: Mutex<HashMap<u64, Peer>>,
    limits: Limits,
    connections: Mutex<ConnectionCounts>,
}

#[derive(Debug, Default)]
struct ConnectionCounts {
    total: usize,
    per_ip: HashMap<IpAddr, usize>,
}

impl Shared {
    pub fn new() -> Self {
        Self::with_limits(Limits::default())
    }

    /// Shared state with custom limits (the CLI reads them from the environment).
    pub fn with_limits(limits: Limits) -> Self {
        Self {
            hub: Mutex::new(Hub::with_limits(limits)),
            peers: Mutex::new(HashMap::new()),
            limits,
            connections: Mutex::new(ConnectionCounts::default()),
        }
    }

    fn hub(&self) -> std::sync::MutexGuard<'_, Hub> {
        self.hub.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn peers(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Peer>> {
        self.peers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn connections(&self) -> std::sync::MutexGuard<'_, ConnectionCounts> {
        self.connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Reserve one connection slot for `ip`, or explain why it was refused.
    fn open_connection(&self, ip: IpAddr) -> Result<(), String> {
        let mut counts = self.connections();
        if counts.total >= self.limits.max_connections {
            return Err(format!(
                "the relay is full: at most {} connections; try again later",
                self.limits.max_connections
            ));
        }
        let from_ip = counts.per_ip.get(&ip).copied().unwrap_or(0);
        if from_ip >= self.limits.max_connections_per_ip {
            return Err(format!(
                "too many connections from your address: at most {}; try again later",
                self.limits.max_connections_per_ip
            ));
        }
        counts.total += 1;
        *counts.per_ip.entry(ip).or_insert(0) += 1;
        Ok(())
    }

    fn close_connection(&self, ip: IpAddr) {
        let mut counts = self.connections();
        counts.total = counts.total.saturating_sub(1);
        let remove = match counts.per_ip.get_mut(&ip) {
            Some(count) => {
                *count = count.saturating_sub(1);
                *count == 0
            }
            None => false,
        };
        if remove {
            counts.per_ip.remove(&ip);
        }
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}

struct Peer {
    room: String,
    player: Option<String>,
    tx: mpsc::UnboundedSender<String>,
}

/// Build the relay router. `state` is shared with every WebSocket task.
pub fn app(state: Arc<Shared>) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/ws", get(upgrade))
        .with_state(state)
}

/// Serve the relay on `addr` until Ctrl-C, announcing the page and WebSocket URLs.
///
/// The CLI's entry point; `serve_listener` is the part the app reuses after it
/// binds the port itself.
pub async fn serve(addr: std::net::SocketAddr) -> std::io::Result<()> {
    serve_with(addr, Limits::default()).await
}

/// `serve` with explicit limits (the CLI's entry point, which reads the environment).
pub async fn serve_with(addr: std::net::SocketAddr, limits: Limits) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let port = listener.local_addr()?.port();
    println!("ryu-relay: page      http://localhost:{port}/?room=main");
    println!("ryu-relay: websocket ws://localhost:{port}/ws");
    println!("ryu-relay: listening on {addr}");
    let state = Arc::new(Shared::with_limits(limits));
    axum::serve(
        listener,
        app(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await?;
    println!("ryu-relay: stopped");
    Ok(())
}

/// Serve a listener the caller already bound, until the process exits.
///
/// The app binds first so a busy port is reported inside the launcher.
pub async fn serve_listener(listener: tokio::net::TcpListener) -> std::io::Result<()> {
    let state = Arc::new(Shared::new());
    axum::serve(
        listener,
        app(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
}

async fn shutdown() {
    let _ = tokio::signal::ctrl_c().await;
}

async fn page() -> impl IntoResponse {
    Html(PAGE)
}

async fn upgrade(
    upgrade: WebSocketUpgrade,
    State(state): State<Arc<Shared>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let cf = headers
        .get("cf-connecting-ip")
        .and_then(|value| value.to_str().ok());
    let forwarded = headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok());
    let ip = state.limits.client_ip(peer.ip(), cf, forwarded);
    upgrade
        .max_message_size(256 * 1024)
        .on_upgrade(move |socket| connection(socket, state, ip))
}

/// Releases the IP's connection slot when its task ends, even on an abort.
struct ConnectionGuard {
    state: Arc<Shared>,
    ip: IpAddr,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.state.close_connection(self.ip);
    }
}

async fn connection(socket: WebSocket, state: Arc<Shared>, ip: IpAddr) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            if sink.send(Message::text(text)).await.is_err() {
                break;
            }
        }
    });

    if let Err(message) = state.open_connection(ip) {
        let _ = tx.send(error_text(&message));
        drop(tx);
        finish_writer(writer).await;
        return;
    }
    let _guard = ConnectionGuard {
        state: Arc::clone(&state),
        ip,
    };

    let mut client = state.hub().connect();
    let own = tx.clone();
    let hello_deadline = Instant::now() + state.limits.hello_timeout;
    let idle_timeout = state.limits.idle_timeout;
    let mut terminal: Option<String> = None;

    loop {
        let next = if client.room.is_none() {
            match timeout_at(hello_deadline, stream.next()).await {
                Ok(next) => next,
                Err(_) => {
                    terminal = Some(format!(
                        "hello timeout: send hello within {} seconds",
                        state.limits.hello_timeout.as_secs_f64()
                    ));
                    break;
                }
            }
        } else {
            match timeout(idle_timeout, stream.next()).await {
                Ok(next) => next,
                Err(_) => {
                    terminal = Some(format!(
                        "idle timeout: closed after {} seconds without a message",
                        state.limits.idle_timeout.as_secs_f64()
                    ));
                    break;
                }
            }
        };
        let Some(incoming) = next else { break };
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
    if let Some(message) = terminal {
        let _ = own.send(error_text(&message));
    }

    drop(own);
    drop(tx);
    finish_writer(writer).await;
}

/// Let the writer drain queued texts (the terminal error) and close the socket; give up after a
/// second so a dead peer cannot hold the task.
async fn finish_writer(mut writer: JoinHandle<()>) {
    tokio::select! {
        _ = &mut writer => {}
        _ = tokio::time::sleep(Duration::from_secs(1)) => {
            writer.abort();
        }
    }
}

/// Keep the peer map in sync with the room the hub assigned to this connection.
fn register(state: &Shared, client: &crate::room::Client, tx: &mpsc::UnboundedSender<String>) {
    let Some(room) = &client.room else { return };
    let mut peers = state.peers();
    peers.entry(client.id).or_insert_with(|| Peer {
        room: room.clone(),
        player: client.player.clone(),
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
            Reply::ToPlayer { room, player, text } => {
                let peers = state.peers();
                for peer in peers
                    .values()
                    .filter(|peer| peer.room == room && peer.player.as_deref() == Some(player.as_str()))
                {
                    let _ = peer.tx.send(text.clone());
                }
            }
            Reply::ToOthers { room, except, text } => {
                let peers = state.peers();
                for (_, peer) in peers
                    .iter()
                    .filter(|(id, peer)| **id != except && peer.room == room)
                {
                    let _ = peer.tx.send(text.clone());
                }
            }
        }
    }
}
