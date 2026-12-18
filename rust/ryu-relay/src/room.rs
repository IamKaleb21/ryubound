//! Pure room/state logic for the relay: no I/O, no async, no axum.
//!
//! Spec S5: a client sends `{"type":"hello","room":"<id>","player":"<name>"}` and
//! then opaque `{"type":"state", ...}` messages. The hub keeps the last state per
//! player per room and renders snapshots and presence for the WebSocket layer.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::limits::Limits;

/// Identifier of one WebSocket connection.
pub type ConnId = u64;

/// One connection as seen by the hub.
#[derive(Debug, Default, Clone)]
pub struct Client {
    pub id: ConnId,
    pub room: Option<String>,
    pub player: Option<String>,
}

/// Work the caller must deliver after an event.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// Send to the connection that produced the event.
    ToSender(String),
    /// Send to every connection joined to `room`, including the sender.
    ToRoom { room: String, text: String },
    /// Send to every live connection of `player` in `room`.
    ToPlayer {
        room: String,
        player: String,
        text: String,
    },
    /// Send to every live connection of `room` except the one with id `except`.
    ToOthers {
        room: String,
        except: ConnId,
        text: String,
    },
}

/// Where the hub keeps the last state of every player.
#[derive(Debug)]
pub struct Hub {
    rooms: BTreeMap<String, Room>,
    next_id: ConnId,
    limits: Limits,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Default)]
struct Room {
    /// Last state per player, kept after the player disconnects.
    states: BTreeMap<String, Value>,
    /// Live connections per player name (one player may open several tabs).
    online: BTreeMap<String, usize>,
    /// Every live connection joined to the room, viewers included.
    live: usize,
}

#[derive(Serialize)]
struct Envelope<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    room: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    players: Option<&'a BTreeMap<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    online: Option<Vec<&'a str>>,
}

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    message: String,
}

#[derive(Serialize)]
struct MessageEnvelope<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    player: &'a str,
    body: &'a Value,
}

#[derive(Serialize)]
struct PosEnvelope<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    player: &'a str,
    pos: &'a Value,
}

impl Hub {
    pub fn new() -> Self {
        Self::with_limits(Limits::default())
    }

    /// A hub with the given limits (the server shares them with `Limits::default()` for LAN play).
    pub fn with_limits(limits: Limits) -> Self {
        Self {
            rooms: BTreeMap::new(),
            next_id: 0,
            limits,
        }
    }

    /// The limits this hub enforces.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Allocate a connection handle. Ids are never reused.
    pub fn connect(&mut self) -> Client {
        let id = self.next_id;
        self.next_id += 1;
        Client {
            id,
            room: None,
            player: None,
        }
    }

    /// Apply one inbound text message and return what must be delivered.
    pub fn handle(&mut self, client: &mut Client, text: &str) -> Vec<Reply> {
        let value: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(err) => return vec![Reply::ToSender(error_text(&format!("invalid JSON: {err}")))],
        };
        let Some(object) = value.as_object() else {
            return vec![Reply::ToSender(error_text("message must be a JSON object"))];
        };
        let Some(kind) = object.get("type").and_then(Value::as_str) else {
            return vec![Reply::ToSender(error_text("missing type"))];
        };

        match kind {
            "hello" => self.hello(client, object),
            "state" => self.state(client, &value),
            "to" => self.to(client, object),
            "pos" => self.pos(client, object),
            other => vec![Reply::ToSender(error_text(&format!(
                "unknown type: {other}"
            )))],
        }
    }

    fn hello(&mut self, client: &mut Client, object: &Map<String, Value>) -> Vec<Reply> {
        if client.room.is_some() {
            return vec![Reply::ToSender(error_text("already joined"))];
        }
        let Some(room) = object.get("room").and_then(Value::as_str) else {
            return vec![Reply::ToSender(error_text("hello requires a room"))];
        };
        if room.is_empty() {
            return vec![Reply::ToSender(error_text(
                "hello requires a non-empty room",
            ))];
        }
        let player = match object.get("player") {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) if !name.is_empty() => Some(name.clone()),
            Some(_) => {
                return vec![Reply::ToSender(error_text(
                    "player must be a non-empty string",
                ))];
            }
        };

        // Limits are checked before anything changes, so a rejected client leaves no trace.
        let starting_room = self.rooms.get(room).is_none_or(|existing| existing.live == 0);
        if starting_room {
            let active = self
                .rooms
                .values()
                .filter(|existing| existing.live > 0)
                .count();
            if active >= self.limits.max_rooms {
                return vec![Reply::ToSender(error_text(&format!(
                    "the relay is full: at most {} rooms can be active at once",
                    self.limits.max_rooms
                )))];
            }
        }
        if let Some(name) = &player {
            let online = self
                .rooms
                .get(room)
                .map_or(0, |existing| existing.online.len());
            let already_online = self
                .rooms
                .get(room)
                .is_some_and(|existing| existing.online.contains_key(name));
            if !already_online && online >= self.limits.max_players_per_room {
                return vec![Reply::ToSender(error_text(&format!(
                    "room is full: at most {} players can play in a room",
                    self.limits.max_players_per_room
                )))];
            }
        }

        client.room = Some(room.to_string());
        client.player = player.clone();

        let became_online = {
            let entry = self.rooms.entry(room.to_string()).or_default();
            entry.live += 1;
            match &player {
                Some(name) => {
                    let count = entry.online.entry(name.clone()).or_insert(0);
                    *count += 1;
                    *count == 1
                }
                None => false,
            }
        };

        let mut replies = Vec::new();
        if became_online {
            replies.push(Reply::ToRoom {
                room: room.to_string(),
                text: self.presence_text(room),
            });
        } else {
            // A page (or a second window of a player) opened later still has to learn who is online.
            replies.push(Reply::ToSender(self.presence_text(room)));
        }
        replies.push(Reply::ToSender(self.snapshot_text(room)));
        replies
    }

    fn state(&mut self, client: &Client, message: &Value) -> Vec<Reply> {
        let Some(room) = client.room.clone() else {
            return vec![Reply::ToSender(error_text("send hello before state"))];
        };
        let Some(player) = client.player.clone() else {
            return vec![Reply::ToSender(error_text("viewers cannot send state"))];
        };

        self.rooms
            .entry(room.clone())
            .or_default()
            .states
            .insert(player, message.clone());

        vec![Reply::ToRoom {
            text: self.snapshot_text(&room),
            room,
        }]
    }

    /// Route a `to` message to one other player of the sender's room.
    ///
    /// The sender name comes from the connection's `hello`, never from the message.
    /// Nothing is stored and nothing is broadcast to the whole room.
    fn to(&self, client: &Client, object: &Map<String, Value>) -> Vec<Reply> {
        let Some(room) = client.room.clone() else {
            return vec![Reply::ToSender(error_text("send hello before to"))];
        };
        let Some(sender) = client.player.clone() else {
            return vec![Reply::ToSender(error_text("viewers cannot send to"))];
        };
        let target = match object.get("player") {
            Some(Value::String(name)) if !name.is_empty() => name.clone(),
            _ => {
                return vec![Reply::ToSender(error_text(
                    "to requires a non-empty player",
                ))];
            }
        };
        if target == sender {
            return vec![Reply::ToSender(error_text("cannot send to yourself"))];
        }
        let Some(body) = object.get("body") else {
            return vec![Reply::ToSender(error_text("to requires a body"))];
        };

        if !self.online(&room).iter().any(|name| name == &target) {
            return vec![Reply::ToSender(message_text("undelivered", &target, body))];
        }
        vec![Reply::ToPlayer {
            room,
            player: target,
            text: message_text("from", &sender, body),
        }]
    }

    /// Broadcast a `pos` to every other live connection of the sender's room.
    ///
    /// The sender name comes from the connection's `hello`, never from the message.
    /// Nothing is stored and the payload is passed through unchanged.
    fn pos(&self, client: &Client, object: &Map<String, Value>) -> Vec<Reply> {
        let Some(room) = client.room.clone() else {
            return vec![Reply::ToSender(error_text("send hello before pos"))];
        };
        let Some(sender) = client.player.clone() else {
            return vec![Reply::ToSender(error_text("viewers cannot send pos"))];
        };
        let Some(pos) = object.get("pos").filter(|value| value.is_object()) else {
            return vec![Reply::ToSender(error_text("pos requires an object"))];
        };

        vec![Reply::ToOthers {
            room,
            except: client.id,
            text: pos_text(&sender, pos),
        }]
    }

    /// Forget a connection. Player state stays; presence is rebroadcast when it changes.
    pub fn leave(&mut self, client: &Client) -> Vec<Reply> {
        let Some(room_name) = &client.room else {
            return Vec::new();
        };

        let mut went_offline = false;
        let mut empty = false;
        if let Some(room) = self.rooms.get_mut(room_name) {
            room.live = room.live.saturating_sub(1);
            if let Some(player) = &client.player
                && let Some(count) = room.online.get_mut(player)
            {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    room.online.remove(player);
                    went_offline = true;
                }
            }
            empty = room.live == 0 && room.states.is_empty();
        }
        if empty {
            self.rooms.remove(room_name);
        }

        if went_offline {
            vec![Reply::ToRoom {
                room: room_name.clone(),
                text: self.presence_text(room_name),
            }]
        } else {
            Vec::new()
        }
    }

    /// `{"type":"snapshot","room":..,"players":{"<name>":<last state>}}`
    pub fn snapshot_text(&self, room: &str) -> String {
        let empty = BTreeMap::new();
        let players = self
            .rooms
            .get(room)
            .map(|room| &room.states)
            .unwrap_or(&empty);
        let envelope = Envelope {
            kind: "snapshot",
            room,
            players: Some(players),
            online: None,
        };
        serde_json::to_string(&envelope).expect("a snapshot always serializes")
    }

    /// `{"type":"presence","room":..,"online":["<name>", ..]}`
    pub fn presence_text(&self, room: &str) -> String {
        let online = self
            .rooms
            .get(room)
            .map(|room| {
                room.online
                    .iter()
                    .filter(|(_, count)| **count > 0)
                    .map(|(name, _)| name.as_str())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let envelope = Envelope {
            kind: "presence",
            room,
            players: None,
            online: Some(online),
        };
        serde_json::to_string(&envelope).expect("a presence envelope always serializes")
    }

    /// Last state a player sent to a room.
    pub fn last_state(&self, room: &str, player: &str) -> Option<&Value> {
        self.rooms.get(room)?.states.get(player)
    }

    /// Player names with at least one live connection, sorted.
    pub fn online(&self, room: &str) -> Vec<String> {
        self.rooms
            .get(room)
            .map(|room| {
                room.online
                    .iter()
                    .filter(|(_, count)| **count > 0)
                    .map(|(name, _)| name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// `{"type":"from"|"undelivered","player":"<name>","body":<as sent>}`
fn message_text(kind: &str, player: &str, body: &Value) -> String {
    let envelope = MessageEnvelope {
        kind,
        player,
        body,
    };
    serde_json::to_string(&envelope).expect("a message envelope always serializes")
}

/// `{"type":"pos","player":"<name>","pos":<as sent>}`
fn pos_text(player: &str, pos: &Value) -> String {
    let envelope = PosEnvelope {
        kind: "pos",
        player,
        pos,
    };
    serde_json::to_string(&envelope).expect("a pos envelope always serializes")
}

/// `{"type":"error","message":"..."}`, for calls that do not go through the hub.
pub fn error_text(message: &str) -> String {
    let envelope = ErrorEnvelope {
        kind: "error",
        message: message.to_string(),
    };
    serde_json::to_string(&envelope).expect("an error envelope always serializes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Rendered replies as `(target room, parsed JSON)`; `None` means "sender only".
    fn render(replies: &[Reply]) -> Vec<(Option<String>, Value)> {
        replies
            .iter()
            .map(|reply| match reply {
                Reply::ToSender(text) => (None, serde_json::from_str(text).expect("valid JSON")),
                Reply::ToRoom { room, text } => (
                    Some(room.clone()),
                    serde_json::from_str(text).expect("valid JSON"),
                ),
                Reply::ToPlayer { room, text, .. } => (
                    Some(room.clone()),
                    serde_json::from_str(text).expect("valid JSON"),
                ),
                Reply::ToOthers { room, text, .. } => (
                    Some(room.clone()),
                    serde_json::from_str(text).expect("valid JSON"),
                ),
            })
            .collect()
    }

    fn error_message(replies: &[Reply]) -> String {
        let parts = render(replies);
        assert_eq!(parts.len(), 1, "expected a single error reply");
        assert_eq!(parts[0].1["type"], "error");
        parts[0].1["message"]
            .as_str()
            .expect("error carries a message")
            .to_string()
    }

    fn snapshot(replies: &[Reply]) -> Value {
        render(replies)
            .into_iter()
            .find(|(_, value)| value["type"] == "snapshot")
            .expect("a snapshot reply")
            .1
    }

    fn join(hub: &mut Hub, room: &str, player: &str) -> Client {
        let mut client = hub.connect();
        let hello = json!({"type": "hello", "room": room, "player": player}).to_string();
        hub.handle(&mut client, &hello);
        client
    }

    #[test]
    fn state_before_hello_is_an_error_and_stores_nothing() {
        let mut hub = Hub::new();
        let mut client = hub.connect();
        let replies = hub.handle(&mut client, r#"{"type":"state","party":[]}"#);

        assert!(error_message(&replies).contains("hello"));
        assert_eq!(hub.last_state("r", "ana"), None);
    }

    #[test]
    fn malformed_json_is_an_error_and_connection_survives() {
        let mut hub = Hub::new();
        let mut client = hub.connect();

        for bad in ["not json", "[]", "{}", r#"{"type":42}"#] {
            let replies = hub.handle(&mut client, bad);
            let message = error_message(&replies);
            assert!(!message.is_empty(), "{bad} must produce a message");
        }

        let hello = json!({"type": "hello", "room": "r", "player": "ana"}).to_string();
        let replies = hub.handle(&mut client, &hello);
        assert_eq!(snapshot(&replies)["players"], json!({}));
    }

    #[test]
    fn hello_sends_a_snapshot_to_the_joining_client() {
        let mut hub = Hub::new();
        let mut client = hub.connect();
        let replies = hub.handle(
            &mut client,
            &json!({"type": "hello", "room": "r", "player": "ana"}).to_string(),
        );

        let parts = render(&replies);
        assert_eq!(parts.len(), 2, "presence then snapshot");
        assert_eq!(parts[0].0.as_deref(), Some("r"));
        assert_eq!(
            parts[0].1,
            json!({"type": "presence", "room": "r", "online": ["ana"]})
        );
        assert_eq!(parts[1].0, None);
        assert_eq!(
            parts[1].1,
            json!({"type": "snapshot", "room": "r", "players": {}})
        );
    }

    #[test]
    fn hello_requires_a_non_empty_room() {
        let mut hub = Hub::new();
        let mut client = hub.connect();

        for hello in [
            json!({"type": "hello"}),
            json!({"type": "hello", "room": ""}),
        ] {
            let replies = hub.handle(&mut client, &hello.to_string());
            assert!(error_message(&replies).contains("room"));
        }
    }

    #[test]
    fn hello_rejects_an_empty_player_but_allows_null() {
        let mut hub = Hub::new();
        let mut client = hub.connect();

        let replies = hub.handle(
            &mut client,
            &json!({"type": "hello", "room": "r", "player": ""}).to_string(),
        );
        assert!(error_message(&replies).contains("player"));

        let replies = hub.handle(
            &mut client,
            &json!({"type": "hello", "room": "r", "player": null}).to_string(),
        );
        assert_eq!(snapshot(&replies)["players"], json!({}));
        assert_eq!(client.player, None, "null player is a viewer");
    }

    #[test]
    fn unknown_type_is_an_error() {
        let mut hub = Hub::new();
        let mut client = hub.connect();
        let replies = hub.handle(&mut client, r#"{"type":"wave"}"#);

        assert!(error_message(&replies).contains("wave"));
    }

    #[test]
    fn state_is_stored_exactly_as_sent() {
        let mut hub = Hub::new();
        let mut client = join(&mut hub, "r", "ana");

        let state = json!({
            "type": "state",
            "zone": "Nacrene City",
            "badges": 3,
            "party": [{"species": "Pikachu", "nickname": null, "level": 12, "hp": 30, "maxHp": 35, "dead": false}],
            "extra": {"nested": [1, 2, 3]},
        });
        let replies = hub.handle(&mut client, &state.to_string());

        assert_eq!(hub.last_state("r", "ana"), Some(&state));
        let parts = render(&replies);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].0.as_deref(), Some("r"));
        assert_eq!(parts[0].1["players"]["ana"], state);
    }

    #[test]
    fn state_reaches_every_client_of_the_room() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        join(&mut hub, "r", "beto");

        let replies = hub.handle(
            &mut ana,
            &json!({"type": "state", "zone": "Route 3"}).to_string(),
        );

        let parts = render(&replies);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].0.as_deref(), Some("r"));
        assert_eq!(parts[0].1["players"]["ana"]["zone"], "Route 3");
    }

    #[test]
    fn snapshot_carries_every_player_state_sorted_by_name() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let mut beto = join(&mut hub, "r", "beto");

        hub.handle(
            &mut beto,
            &json!({"type": "state", "zone": "B"}).to_string(),
        );
        let replies = hub.handle(&mut ana, &json!({"type": "state", "zone": "A"}).to_string());

        let text = match &replies[0] {
            Reply::ToRoom { text, .. } => text.clone(),
            other => panic!("expected a room reply, got {other:?}"),
        };
        let players = snapshot(&[Reply::ToRoom {
            room: "r".to_string(),
            text: text.clone(),
        }])["players"]
            .clone();
        let names: Vec<&String> = players
            .as_object()
            .expect("players object")
            .keys()
            .collect();
        assert_eq!(names, vec!["ana", "beto"], "snapshot order is stable");
    }

    #[test]
    fn viewer_joins_silently_and_cannot_send_state() {
        let mut hub = Hub::new();
        let mut viewer = hub.connect();
        let replies = hub.handle(
            &mut viewer,
            &json!({"type": "hello", "room": "r"}).to_string(),
        );

        let parts = render(&replies);
        assert_eq!(
            parts.len(),
            2,
            "the viewer alone gets who is online, then the snapshot"
        );
        assert!(
            matches!(replies[0], Reply::ToSender(_)),
            "no room broadcast without a player"
        );
        assert_eq!(
            parts[0].1,
            json!({"type": "presence", "room": "r", "online": []})
        );
        assert_eq!(parts[1].1["type"], "snapshot");

        let replies = hub.handle(&mut viewer, r#"{"type":"state","zone":"x"}"#);
        assert!(error_message(&replies).contains("viewer"));
        assert_eq!(hub.last_state("r", "viewer"), None);
    }

    #[test]
    fn a_page_opened_after_the_players_joined_sees_them_online() {
        let mut hub = Hub::new();
        let _ana = join(&mut hub, "r", "ana");
        let mut viewer = hub.connect();
        let replies = hub.handle(
            &mut viewer,
            &json!({"type": "hello", "room": "r"}).to_string(),
        );
        let parts = render(&replies);
        assert_eq!(
            parts[0].1,
            json!({"type": "presence", "room": "r", "online": ["ana"]})
        );
    }

    #[test]
    fn presence_tracks_join_and_leave_and_states_survive() {
        let mut hub = Hub::new();
        let ana = join(&mut hub, "r", "ana");
        let beto = join(&mut hub, "r", "beto");
        assert_eq!(hub.online("r"), vec!["ana".to_string(), "beto".to_string()]);

        let replies = hub.leave(&beto);
        let parts = render(&replies);
        assert_eq!(parts.len(), 1);
        assert_eq!(
            parts[0].1,
            json!({"type": "presence", "room": "r", "online": ["ana"]})
        );
        assert_eq!(hub.online("r"), vec!["ana".to_string()]);
        assert_eq!(
            snapshot(&[Reply::ToSender(hub.snapshot_text("r"))])["players"],
            json!({})
        );

        let replies = hub.leave(&ana);
        assert_eq!(render(&replies)[0].1["online"], json!([]));
        assert_eq!(hub.online("r"), Vec::<String>::new());
    }

    #[test]
    fn a_disconnected_player_keeps_its_last_state_in_the_snapshot() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        hub.handle(
            &mut ana,
            &json!({"type": "state", "zone": "Nacrene City"}).to_string(),
        );
        hub.leave(&ana);

        let snapshot: Value = serde_json::from_str(&hub.snapshot_text("r")).expect("valid JSON");
        assert_eq!(snapshot["players"]["ana"]["zone"], "Nacrene City");
        assert_eq!(hub.online("r"), Vec::<String>::new());
    }

    #[test]
    fn a_second_tab_of_the_same_player_keeps_it_online() {
        let mut hub = Hub::new();
        let first = join(&mut hub, "r", "ana");
        let second = join(&mut hub, "r", "ana");

        let replies = hub.leave(&first);
        assert!(replies.is_empty(), "still online through the second tab");
        assert_eq!(hub.online("r"), vec!["ana".to_string()]);

        let replies = hub.leave(&second);
        assert_eq!(render(&replies)[0].1["online"], json!([]));
    }

    #[test]
    fn rejoining_is_rejected() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let replies = hub.handle(
            &mut ana,
            &json!({"type": "hello", "room": "other", "player": "ana"}).to_string(),
        );

        assert!(error_message(&replies).contains("already"));
        assert_eq!(ana.room.as_deref(), Some("r"));
    }

    #[test]
    fn rooms_are_isolated() {
        let mut hub = Hub::new();
        let mut one = join(&mut hub, "one", "ana");
        join(&mut hub, "two", "beto");

        let replies = hub.handle(&mut one, r#"{"type":"state","zone":"Route 1"}"#);
        let parts = render(&replies);
        assert_eq!(parts[0].0.as_deref(), Some("one"));
        assert_eq!(parts[0].1["players"].as_object().expect("players").len(), 1);

        let two: Value = serde_json::from_str(&hub.snapshot_text("two")).expect("valid JSON");
        assert_eq!(two["players"], json!({}));
    }

    /// The single addressed reply as `(room, player, parsed JSON)`.
    fn addressed(replies: &[Reply]) -> (String, String, Value) {
        assert_eq!(replies.len(), 1, "expected one addressed reply");
        match &replies[0] {
            Reply::ToPlayer { room, player, text } => (
                room.clone(),
                player.clone(),
                serde_json::from_str(text).expect("valid JSON"),
            ),
            other => panic!("expected a player-addressed reply, got {other:?}"),
        }
    }

    fn to_message(target: &str, body: Value) -> String {
        json!({"type": "to", "player": target, "body": body}).to_string()
    }

    #[test]
    fn to_reaches_the_target_stamped_with_the_sender_hello_name() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let _beto = join(&mut hub, "r", "beto");

        let body = json!({"offer": 3, "nested": [1, {"x": true}]});
        let replies = hub.handle(&mut ana, &to_message("beto", body.clone()));

        let (room, player, message) = addressed(&replies);
        assert_eq!(room, "r");
        assert_eq!(player, "beto");
        assert_eq!(
            message,
            json!({"type": "from", "player": "ana", "body": body})
        );
    }

    #[test]
    fn to_accepts_any_json_body_including_null() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let _beto = join(&mut hub, "r", "beto");

        for body in [json!(null), json!(42), json!("hi"), json!([1, 2])] {
            let replies = hub.handle(&mut ana, &to_message("beto", body.clone()));
            let (_, _, message) = addressed(&replies);
            assert_eq!(message["body"], body, "body is passed through unchanged");
        }
    }

    #[test]
    fn to_to_an_offline_player_is_undelivered_to_the_sender() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let _elsewhere = join(&mut hub, "other", "beto");

        let body = json!({"offer": 3});
        let replies = hub.handle(&mut ana, &to_message("beto", body.clone()));

        let parts = render(&replies);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].0, None);
        assert_eq!(
            parts[0].1,
            json!({"type": "undelivered", "player": "beto", "body": body})
        );

        let _beto = join(&mut hub, "r", "beto");
        hub.leave(&_beto);
        let replies = hub.handle(&mut ana, &to_message("beto", body.clone()));
        let parts = render(&replies);
        assert_eq!(parts[0].1["type"], "undelivered", "left player is offline");
    }

    #[test]
    fn to_before_hello_is_an_error() {
        let mut hub = Hub::new();
        let mut client = hub.connect();
        let replies = hub.handle(&mut client, &to_message("beto", json!({})));

        assert!(error_message(&replies).contains("hello"));
    }

    #[test]
    fn to_from_a_viewer_is_an_error() {
        let mut hub = Hub::new();
        let mut viewer = hub.connect();
        hub.handle(
            &mut viewer,
            &json!({"type": "hello", "room": "r"}).to_string(),
        );
        let _beto = join(&mut hub, "r", "beto");

        let replies = hub.handle(&mut viewer, &to_message("beto", json!({})));
        assert!(error_message(&replies).contains("viewer"));
    }

    #[test]
    fn to_rejects_a_missing_non_string_or_empty_player() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let _beto = join(&mut hub, "r", "beto");

        for message in [
            json!({"type": "to", "body": {}}),
            json!({"type": "to", "player": 42, "body": {}}),
            json!({"type": "to", "player": "", "body": {}}),
        ] {
            let replies = hub.handle(&mut ana, &message.to_string());
            assert!(error_message(&replies).contains("player"), "{message}");
        }
    }

    #[test]
    fn to_without_a_body_is_an_error() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let _beto = join(&mut hub, "r", "beto");

        let replies = hub.handle(&mut ana, r#"{"type":"to","player":"beto"}"#);

        assert!(error_message(&replies).contains("body"));
    }

    #[test]
    fn to_yourself_is_an_error() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let _beto = join(&mut hub, "r", "beto");

        let replies = hub.handle(&mut ana, &to_message("ana", json!({"offer": 1})));

        assert!(error_message(&replies).contains("yourself"));
    }

    #[test]
    fn to_is_not_stored_and_broadcasts_nothing() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let _beto = join(&mut hub, "r", "beto");
        hub.handle(&mut ana, &json!({"type": "state", "zone": "A"}).to_string());

        let body = json!({"type": "state", "zone": "FORGED", "offer": 3});
        let replies = hub.handle(&mut ana, &to_message("beto", body));

        assert!(matches!(replies[0], Reply::ToPlayer { .. }), "never a room broadcast");
        assert_eq!(
            hub.last_state("r", "ana"),
            Some(&json!({"type": "state", "zone": "A"})),
            "the sender's state is untouched"
        );
        assert_eq!(hub.last_state("r", "beto"), None);
        assert_eq!(hub.online("r"), vec!["ana".to_string(), "beto".to_string()]);
        let snapshot: Value = serde_json::from_str(&hub.snapshot_text("r")).expect("valid JSON");
        assert_eq!(
            snapshot["players"],
            json!({"ana": {"type": "state", "zone": "A"}}),
            "to messages never enter the snapshot"
        );
    }

    fn pos_reply(replies: &[Reply]) -> (String, ConnId, Value) {
        assert_eq!(replies.len(), 1, "expected one broadcast reply");
        match &replies[0] {
            Reply::ToOthers { room, except, text } => (
                room.clone(),
                *except,
                serde_json::from_str(text).expect("valid JSON"),
            ),
            other => panic!("expected a broadcast reply, got {other:?}"),
        }
    }

    fn pos_payload() -> Value {
        json!({"zone": 443, "x": 12.5, "y": 8.0, "facing": 1, "sprite": 240, "moving": true})
    }

    #[test]
    fn pos_reaches_the_other_connections_of_the_room_only() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let beto = join(&mut hub, "r", "beto");
        let mut viewer = hub.connect();
        hub.handle(
            &mut viewer,
            &json!({"type": "hello", "room": "r"}).to_string(),
        );
        let carlos = join(&mut hub, "other", "carlos");

        let replies = hub.handle(
            &mut ana,
            &json!({"type": "pos", "pos": pos_payload()}).to_string(),
        );

        let (room, except, _) = pos_reply(&replies);
        assert_eq!(room, "r", "only the sender's room is targeted");
        assert_eq!(except, ana.id, "the sender is not echoed to itself");
        assert_ne!(beto.id, ana.id);
        assert_ne!(viewer.id, ana.id);
        assert_ne!(carlos.id, ana.id);
    }

    #[test]
    fn pos_is_stamped_with_the_sender_hello_name_and_payload_is_unchanged() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let _beto = join(&mut hub, "r", "beto");

        let pos = pos_payload();
        let replies = hub.handle(
            &mut ana,
            &json!({"type": "pos", "player": "beto", "pos": pos}).to_string(),
        );

        let (_, _, message) = pos_reply(&replies);
        assert_eq!(
            message,
            json!({"type": "pos", "player": "ana", "pos": pos}),
            "the player name comes from hello and the payload is passed through"
        );
    }

    #[test]
    fn pos_is_not_stored_and_leaves_the_snapshot_unchanged() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let _beto = join(&mut hub, "r", "beto");
        hub.handle(&mut ana, &json!({"type": "state", "zone": "A"}).to_string());
        let before = hub.snapshot_text("r");

        let replies = hub.handle(
            &mut ana,
            &json!({"type": "pos", "pos": pos_payload()}).to_string(),
        );

        assert!(matches!(replies[0], Reply::ToOthers { .. }));
        assert_eq!(
            hub.last_state("r", "ana"),
            Some(&json!({"type": "state", "zone": "A"})),
            "the sender's stored state is untouched"
        );
        assert_eq!(hub.last_state("r", "beto"), None);
        assert_eq!(
            hub.snapshot_text("r"),
            before,
            "pos never enters the snapshot"
        );
    }

    #[test]
    fn pos_before_hello_is_an_error() {
        let mut hub = Hub::new();
        let mut client = hub.connect();
        let replies = hub.handle(
            &mut client,
            &json!({"type": "pos", "pos": pos_payload()}).to_string(),
        );

        assert!(error_message(&replies).contains("hello"));
    }

    #[test]
    fn pos_from_a_viewer_is_an_error() {
        let mut hub = Hub::new();
        let mut viewer = hub.connect();
        hub.handle(
            &mut viewer,
            &json!({"type": "hello", "room": "r"}).to_string(),
        );
        let _beto = join(&mut hub, "r", "beto");

        let replies = hub.handle(
            &mut viewer,
            &json!({"type": "pos", "pos": pos_payload()}).to_string(),
        );

        assert!(error_message(&replies).contains("viewer"));
    }

    #[test]
    fn pos_without_an_object_is_an_error() {
        let mut hub = Hub::new();
        let mut ana = join(&mut hub, "r", "ana");
        let _beto = join(&mut hub, "r", "beto");

        for message in [
            json!({"type": "pos"}),
            json!({"type": "pos", "pos": null}),
            json!({"type": "pos", "pos": 42}),
            json!({"type": "pos", "pos": "x"}),
            json!({"type": "pos", "pos": []}),
        ] {
            let replies = hub.handle(&mut ana, &message.to_string());
            assert!(
                error_message(&replies).contains("pos requires an object"),
                "{message}"
            );
        }
    }

    fn limited(max_players_per_room: usize, max_rooms: usize) -> Hub {
        Hub::with_limits(Limits {
            max_players_per_room,
            max_rooms,
            ..Limits::default()
        })
    }

    #[test]
    fn a_full_room_rejects_a_new_player_and_changes_nothing() {
        let mut hub = limited(2, 64);
        let mut ana = join(&mut hub, "r", "ana");
        let _beto = join(&mut hub, "r", "beto");
        let mut carlos = hub.connect();

        let replies = hub.handle(
            &mut carlos,
            &json!({"type": "hello", "room": "r", "player": "carlos"}).to_string(),
        );

        let message = error_message(&replies);
        assert!(message.contains("full"), "{message}");
        assert!(message.contains('2'), "{message}");
        assert_eq!(carlos.room, None, "the rejected client stays unjoined");
        assert_eq!(
            hub.online("r"),
            vec!["ana".to_string(), "beto".to_string()]
        );
        assert_eq!(hub.last_state("r", "carlos"), None);
        let replies = hub.handle(
            &mut ana,
            &json!({"type": "state", "zone": "A"}).to_string(),
        );
        assert_eq!(
            snapshot(&replies)["players"],
            json!({"ana": {"type": "state", "zone": "A"}}),
            "the room still holds only the two players"
        );
    }

    #[test]
    fn a_player_already_in_a_full_room_can_open_another_tab() {
        let mut hub = limited(2, 64);
        join(&mut hub, "r", "ana");
        join(&mut hub, "r", "beto");
        let mut second = hub.connect();

        let replies = hub.handle(
            &mut second,
            &json!({"type": "hello", "room": "r", "player": "ana"}).to_string(),
        );

        assert_eq!(second.room.as_deref(), Some("r"));
        assert_eq!(snapshot(&replies)["room"], "r");
        assert_eq!(hub.online("r"), vec!["ana".to_string(), "beto".to_string()]);
    }

    #[test]
    fn a_room_freed_by_a_player_leave_accepts_a_new_player() {
        let mut hub = limited(2, 64);
        let _ana = join(&mut hub, "r", "ana");
        let beto = join(&mut hub, "r", "beto");
        hub.leave(&beto);
        let mut carlos = hub.connect();

        let replies = hub.handle(
            &mut carlos,
            &json!({"type": "hello", "room": "r", "player": "carlos"}).to_string(),
        );

        assert_eq!(carlos.room.as_deref(), Some("r"));
        assert_eq!(snapshot(&replies)["players"], json!({}));
        assert_eq!(
            hub.online("r"),
            vec!["ana".to_string(), "carlos".to_string()]
        );
    }

    #[test]
    fn a_viewer_does_not_take_a_player_slot_in_a_full_room() {
        let mut hub = limited(1, 64);
        join(&mut hub, "r", "ana");
        let mut viewer = hub.connect();

        let replies = hub.handle(
            &mut viewer,
            &json!({"type": "hello", "room": "r"}).to_string(),
        );

        let parts = render(&replies);
        assert_eq!(
            parts[0].1,
            json!({"type": "presence", "room": "r", "online": ["ana"]})
        );
        assert_eq!(viewer.room.as_deref(), Some("r"));
    }

    #[test]
    fn the_room_limit_blocks_new_rooms_and_frees_when_one_empties() {
        let mut hub = limited(8, 2);
        let _ana = join(&mut hub, "one", "ana");
        let beto = join(&mut hub, "two", "beto");
        let mut carlos = hub.connect();

        let replies = hub.handle(
            &mut carlos,
            &json!({"type": "hello", "room": "three", "player": "carlos"}).to_string(),
        );
        let message = error_message(&replies);
        assert!(message.contains("full"), "{message}");
        assert!(message.contains('2'), "{message}");
        assert_eq!(carlos.room, None);

        // An already active room still accepts players while the cap is reached.
        let mut dave = hub.connect();
        let replies = hub.handle(
            &mut dave,
            &json!({"type": "hello", "room": "one", "player": "dave"}).to_string(),
        );
        assert_eq!(snapshot(&replies)["room"], "one");

        // Leaving an empty room frees its slot for a new room.
        hub.leave(&beto);
        let mut erin = hub.connect();
        let replies = hub.handle(
            &mut erin,
            &json!({"type": "hello", "room": "three", "player": "erin"}).to_string(),
        );
        assert_eq!(snapshot(&replies)["room"], "three");
        assert_eq!(erin.room.as_deref(), Some("three"));
    }

    #[test]
    fn any_room_id_is_accepted_and_nothing_restricts_characters() {
        let mut hub = limited(8, 64);
        let long = "z".repeat(100);
        for room in ["a/b?c=d", "ñandú room", long.as_str()] {
            let mut client = hub.connect();
            let replies = hub.handle(
                &mut client,
                &json!({"type": "hello", "room": room, "player": "p"}).to_string(),
            );
            let snap = snapshot(&replies);
            assert_eq!(snap["room"], room);
            assert_eq!(client.room.as_deref(), Some(room));
        }
    }

    #[test]
    fn hello_and_state_session_is_unchanged() {
        let mut hub = Hub::new();
        let mut ana = hub.connect();

        let replies = hub.handle(
            &mut ana,
            &json!({"type": "hello", "room": "r", "player": "ana"}).to_string(),
        );
        let parts = render(&replies);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].0.as_deref(), Some("r"));
        assert_eq!(
            parts[0].1,
            json!({"type": "presence", "room": "r", "online": ["ana"]})
        );
        assert_eq!(parts[1].0, None);
        assert_eq!(
            parts[1].1,
            json!({"type": "snapshot", "room": "r", "players": {}})
        );

        let state = json!({"type": "state", "zone": "Route 3", "badges": 1});
        let replies = hub.handle(&mut ana, &state.to_string());
        let parts = render(&replies);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].0.as_deref(), Some("r"));
        assert_eq!(
            parts[0].1,
            json!({"type": "snapshot", "room": "r", "players": {"ana": state}})
        );
    }
}
