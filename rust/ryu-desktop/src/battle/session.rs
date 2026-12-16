//! The pure PvP battle session state machine (odd task L31 (2)-(6)).
//!
//! One battle at a time: invite over the relay, accept from the Binder or by talking to the
//! friend's ghost and choosing Combatir, ready handshake, the script variable and event push, the
//! install conditions, the running link (packet timeouts, clean end) and every terminal path.
//! Nothing here touches RAM or the network: the runtime maps each effect to an exact write, a
//! relay message or a page event.

use serde_json::{Value, json};

use crate::shared::link_contract::{CHOICE_BATTLE, VAR_GO_CANCEL, VAR_GO_TRADE};
use crate::trade::hex_decode;

/// Frames an invite may wait for an answer or a decision (~30 s at 60 fps).
pub const INVITE_TIMEOUT_FRAMES: u64 = 1800;
/// Frames Preparing may last (ready handshake, event push and fake table install) before the
/// battle is cancelled (~30 s at 60 fps).
pub const PREPARE_TIMEOUT_FRAMES: u64 = 1800;
/// Frames the link may go without a peer packet before the friend is considered lost (~3 min).
/// A last resort only: a player may think on the move menu for long and it is not proven that the
/// game sends packets meanwhile; a friend who is really gone is caught by room presence first.
pub const PACKET_TIMEOUT_FRAMES: u64 = 10_800;
/// Frames a gap in the peer's packet sequence may last before the link counts as lost (a packet
/// lost on a relay reconnect never arrives; later ones keep coming but cannot be delivered).
pub const LINK_GAP_FRAMES: u64 = 300;
/// Consecutive frames without the game's net state before the link counts as ended (the state
/// changes while the game switches screens; NetIwSystem is freed right after negotiation).
pub const LINK_GONE_FRAMES: u64 = 30;
/// Size of one NetSystem packet in the mailbox rings (spike 3).
pub const PACKET_SIZE: usize = 100;

/// Page hint shown while the friend is lost on the move menu (L30: the game only reacts after
/// the player chooses a move).
pub const HINT_LEFT_MOVE: &str = "Your friend left — choose a move to leave the battle";
/// Page hint when Preparing timed out after the event push and the game may still be on its
/// infrared wait screen (B/A do nothing there; ATRÁS is touch-only).
pub const HINT_IR_WAIT: &str =
    "If the game still shows the infrared wait, tap ATRÁS on the touch screen";
/// Failure reason when the friend's presence disappeared.
pub const ERR_FRIEND_LEFT: &str = "Your friend left.";
/// Failure reason when no peer packet arrived for [`PACKET_TIMEOUT_FRAMES`].
pub const ERR_CONNECTION_LOST: &str = "The connection was lost.";
/// Failure reason when nobody answered the invite in time.
pub const ERR_NO_ANSWER: &str = "No answer from your friend.";
/// Failure reason when an incoming invite was never answered.
pub const ERR_INVITE_EXPIRED: &str = "The battle invite expired.";
/// Failure reason when Preparing never reached the running link before its deadline.
pub const ERR_PREPARE_TIMEOUT: &str = "Could not start the battle in time.";

/// Who is who in the link: the inviter is netId 0 (server), the accepter netId 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattleRole {
    Inviter,
    Accepter,
}

impl BattleRole {
    #[must_use]
    pub fn net_id(self) -> u8 {
        match self {
            BattleRole::Inviter => 0,
            BattleRole::Accepter => 1,
        }
    }

    #[must_use]
    pub fn peer_net_id(self) -> u8 {
        match self {
            BattleRole::Inviter => 1,
            BattleRole::Accepter => 0,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            BattleRole::Inviter => "inviter",
            BattleRole::Accepter => "accepter",
        }
    }
}

/// One relay battle operation. The body is `{"battle":{"kind":...,"id":...[, ...]}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BattleMessage {
    Invite { id: String },
    Accept { id: String },
    Decline { id: String },
    Cancel { id: String },
    Ready { id: String },
    Pkt { id: String, seq: u32, hex: String },
    End { id: String },
}

impl BattleMessage {
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            BattleMessage::Invite { .. } => "invite",
            BattleMessage::Accept { .. } => "accept",
            BattleMessage::Decline { .. } => "decline",
            BattleMessage::Cancel { .. } => "cancel",
            BattleMessage::Ready { .. } => "ready",
            BattleMessage::Pkt { .. } => "pkt",
            BattleMessage::End { .. } => "end",
        }
    }

    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            BattleMessage::Invite { id }
            | BattleMessage::Accept { id }
            | BattleMessage::Decline { id }
            | BattleMessage::Cancel { id }
            | BattleMessage::Ready { id }
            | BattleMessage::Pkt { id, .. }
            | BattleMessage::End { id } => id,
        }
    }

    /// The relay body: `{"battle":{...}}`.
    #[must_use]
    pub fn to_body(&self) -> Value {
        let mut battle = json!({ "kind": self.kind(), "id": self.id() });
        if let BattleMessage::Pkt { seq, hex, .. } = self {
            battle["seq"] = json!(seq);
            battle["hex"] = json!(hex);
        }
        json!({ "battle": battle })
    }

    /// Parse one relay body; `None` when it is not a battle operation with a non-empty id.
    #[must_use]
    pub fn from_body(body: &Value) -> Option<BattleMessage> {
        let battle = body.get("battle")?.as_object()?;
        let kind = battle.get("kind")?.as_str()?;
        let id = battle.get("id")?.as_str()?.trim();
        if id.is_empty() {
            return None;
        }
        let id = id.to_string();
        match kind {
            "invite" => Some(BattleMessage::Invite { id }),
            "accept" => Some(BattleMessage::Accept { id }),
            "decline" => Some(BattleMessage::Decline { id }),
            "cancel" => Some(BattleMessage::Cancel { id }),
            "ready" => Some(BattleMessage::Ready { id }),
            "end" => Some(BattleMessage::End { id }),
            "pkt" => {
                let seq = u32::try_from(battle.get("seq")?.as_u64()?).ok()?;
                let hex = battle.get("hex")?.as_str()?.to_string();
                Some(BattleMessage::Pkt { id, seq, hex })
            }
            _ => None,
        }
    }
}

/// What the page can ask the battle runtime to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BattleCommand {
    Accept { id: String },
    Decline { id: String },
    Cancel { id: String },
}

/// One page battle card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BattleView {
    pub id: String,
    pub role: &'static str,
    pub partner: String,
    pub phase: &'static str,
    pub error: Option<String>,
    pub hint: Option<String>,
}

impl BattleView {
    /// The JSON object the `battle`/`battles` page events carry.
    #[must_use]
    pub fn json(&self) -> Value {
        let mut out = json!({
            "id": self.id,
            "role": self.role,
            "partner": self.partner,
            "phase": self.phase,
        });
        if let Some(error) = &self.error {
            out["error"] = json!(error);
        }
        if let Some(hint) = &self.hint {
            out["hint"] = json!(hint);
        }
        out
    }
}

/// What the runtime must do for one session step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BattleEffect {
    /// Send a battle relay message (`to`/`from`) to the friend.
    Relay { to: String, message: BattleMessage },
    /// Write `VAR_GO` in the active link ScriptWork (`1` start, `2` end the waiting script).
    SetVarGo(u16),
    /// Apply the pre-event writes once the field gate holds (stubs, data, rings, net ids, MAC,
    /// event-push hook).
    Prepare,
    /// Write the event trigger so the TCB hook stub pushes CallIRC.
    PushEvent,
    /// Conditions hold: patch the IR device table, poke `NetIwSystem+0x109 = 0x0D`, patch overlay
    /// 12's level-50 call.
    Install,
    /// The IR table's `isError` must answer TRUE (loss or cancel).
    RaiseError,
    /// Put the original MAC back in both MAC words.
    RestoreMac,
    /// Publish a new page card.
    Page(BattleView),
}

/// One frame of RAM/observation state for the session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BattleObservation {
    pub friend_present: bool,
    /// Our link `ScriptWork` (10250) is active.
    pub script_active: bool,
    /// Its `VAR_CHOICE` (`CHOICE_BATTLE` when the menu chose Combatir).
    pub script_choice: u16,
    /// The trade safe-state field gate (`executor::safe_to_write`) holds.
    pub field_ok: bool,
    /// The runtime applied the pre-event writes for this battle.
    pub prepared: bool,
    /// The L23 install conditions hold in RAM.
    pub install_ready: bool,
    /// After install, the game is still inside the IR event (pNet etc. present).
    pub link_active: bool,
    /// A gap in the peer's packet sequence has lasted [`LINK_GAP_FRAMES`].
    pub link_gap: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Ended,
    Declined,
    Cancelled,
    Failed { error: &'static str, hint: Option<&'static str> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Preparing {
    id: String,
    friend: String,
    role: BattleRole,
    script_side: bool,
    since: u64,
    local_ready: bool,
    peer_ready: bool,
    var_go_sent: bool,
    event_pushed: bool,
    wrote_mac: bool,
    pending: Option<Outcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Linking {
    id: String,
    friend: String,
    role: BattleRole,
    last_rx: u64,
    /// First frame of the current run of frames without the link, if any.
    gone_since: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Idle,
    Inviting { id: String, friend: String, since: u64 },
    Incoming { id: String, friend: String, since: u64 },
    Preparing(Preparing),
    Link(Linking),
}

/// The pure battle session state machine.
pub struct BattleSession {
    state: State,
    view: Option<BattleView>,
    armed: Option<String>,
}

impl Default for BattleSession {
    fn default() -> Self {
        BattleSession::new()
    }
}

impl BattleSession {
    #[must_use]
    pub fn new() -> BattleSession {
        BattleSession {
            state: State::Idle,
            view: None,
            armed: None,
        }
    }

    /// The runtime poked a friend's ghost (the link menu may appear next).
    pub fn on_poked(&mut self, friend: &str) {
        self.armed = Some(friend.to_string());
    }

    /// The ghost poke did not produce the link script.
    pub fn on_missed(&mut self) {
        self.armed = None;
    }

    /// The latest page card (kept after a battle ends until another one starts).
    #[must_use]
    pub fn view(&self) -> Option<&BattleView> {
        self.view.as_ref()
    }

    /// Whether a battle session is in progress (not Idle).
    #[must_use]
    pub fn is_active(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// Talking to ghosts is off while the battle event is being prepared and during the link:
    /// the field is free between the menu script's end and the IR event, and A on the ghost would
    /// open the menu again. An incoming invite stays answerable by talking.
    #[must_use]
    pub fn blocks_trigger(&self) -> bool {
        matches!(self.state, State::Preparing(_) | State::Link(_))
    }

    /// The running link's id, friend and role; `None` until the table is installed.
    #[must_use]
    pub fn linking(&self) -> Option<(&str, &str, BattleRole)> {
        match &self.state {
            State::Link(link) => Some((&link.id, &link.friend, link.role)),
            _ => None,
        }
    }

    /// The friend this session is dealing with, in any active state.
    #[must_use]
    pub fn current_friend(&self) -> Option<&str> {
        match &self.state {
            State::Inviting { friend, .. }
            | State::Incoming { friend, .. } => Some(friend),
            State::Preparing(preparing) => Some(&preparing.friend),
            State::Link(link) => Some(&link.friend),
            State::Idle => None,
        }
    }

    /// This side's role, in any active state.
    #[must_use]
    pub fn current_role(&self) -> Option<BattleRole> {
        match &self.state {
            State::Inviting { .. } => Some(BattleRole::Inviter),
            State::Incoming { .. } => Some(BattleRole::Accepter),
            State::Preparing(preparing) => Some(preparing.role),
            State::Link(link) => Some(link.role),
            State::Idle => None,
        }
    }

    /// The active battle's id, in any active state.
    #[must_use]
    pub fn battle_id(&self) -> Option<&str> {
        match &self.state {
            State::Inviting { id, .. } | State::Incoming { id, .. } => Some(id),
            State::Preparing(preparing) => Some(&preparing.id),
            State::Link(link) => Some(&link.id),
            State::Idle => None,
        }
    }

    fn emit_page(&mut self, view: BattleView, effects: &mut Vec<BattleEffect>) {
        if self.view.as_ref() != Some(&view) {
            self.view = Some(view.clone());
            effects.push(BattleEffect::Page(view));
        }
    }

    fn waiting_view(id: &str, friend: &str, role: BattleRole) -> BattleView {
        BattleView {
            id: id.to_string(),
            role: role.label(),
            partner: friend.to_string(),
            phase: "waiting",
            error: None,
            hint: None,
        }
    }

    fn incoming_view(id: &str, friend: &str) -> BattleView {
        BattleView {
            id: id.to_string(),
            role: BattleRole::Accepter.label(),
            partner: friend.to_string(),
            phase: "invited",
            error: None,
            hint: None,
        }
    }

    fn terminal_effects(
        &mut self,
        outcome: Outcome,
        id: &str,
        friend: &str,
        role: BattleRole,
        effects: &mut Vec<BattleEffect>,
    ) {
        let (phase, error, hint) = match outcome {
            Outcome::Ended => ("ended", None, None),
            Outcome::Declined => ("declined", None, None),
            Outcome::Cancelled => ("cancelled", None, None),
            Outcome::Failed { error, hint } => ("failed", Some(error.to_string()), hint.map(str::to_string)),
        };
        let view = BattleView {
            id: id.to_string(),
            role: role.label(),
            partner: friend.to_string(),
            phase,
            error,
            hint,
        };
        self.emit_page(view, effects);
        self.state = State::Idle;
    }

    /// One frame of observations.
    pub fn tick(
        &mut self,
        frame: u64,
        obs: &BattleObservation,
        new_id: &str,
    ) -> Vec<BattleEffect> {
        let mut effects = Vec::new();
        let state = std::mem::replace(&mut self.state, State::Idle);
        match state {
            State::Idle => {
                if obs.friend_present
                    && obs.script_active
                    && obs.script_choice == CHOICE_BATTLE
                    && let Some(friend) = self.armed.take()
                {
                    let id = new_id.to_string();
                    self.state = State::Inviting {
                        id: id.clone(),
                        friend: friend.clone(),
                        since: frame,
                    };
                    effects.push(BattleEffect::Relay {
                        to: friend.clone(),
                        message: BattleMessage::Invite { id: id.clone() },
                    });
                    let view = Self::waiting_view(&id, &friend, BattleRole::Inviter);
                    self.emit_page(view, &mut effects);
                }
            }
            State::Inviting { id, friend, since } => {
                if !obs.friend_present {
                    effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                    self.terminal_effects(
                        Outcome::Failed { error: ERR_FRIEND_LEFT, hint: None },
                        &id,
                        &friend,
                        BattleRole::Inviter,
                        &mut effects,
                    );
                } else if frame.saturating_sub(since) >= INVITE_TIMEOUT_FRAMES {
                    effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                    self.terminal_effects(
                        Outcome::Failed { error: ERR_NO_ANSWER, hint: None },
                        &id,
                        &friend,
                        BattleRole::Inviter,
                        &mut effects,
                    );
                } else {
                    self.state = State::Inviting { id, friend, since };
                }
            }
            State::Incoming { id, friend, since } => {
                let battle_chosen = obs.script_active && obs.script_choice == CHOICE_BATTLE;
                let talking = battle_chosen && self.armed.as_deref() == Some(friend.as_str());
                if talking && obs.friend_present {
                    self.armed = None;
                    effects.push(BattleEffect::Relay {
                        to: friend.clone(),
                        message: BattleMessage::Accept { id: id.clone() },
                    });
                    let view = Self::waiting_view(&id, &friend, BattleRole::Accepter);
                    self.emit_page(view, &mut effects);
                    self.state = State::Preparing(Preparing {
                        id,
                        friend,
                        role: BattleRole::Accepter,
                        script_side: true,
                        since: frame,
                        local_ready: false,
                        peer_ready: false,
                        var_go_sent: false,
                        event_pushed: false,
                        wrote_mac: false,
                        pending: None,
                    });
                } else if !obs.friend_present {
                    self.terminal_effects(
                        Outcome::Failed { error: ERR_FRIEND_LEFT, hint: None },
                        &id,
                        &friend,
                        BattleRole::Accepter,
                        &mut effects,
                    );
                } else if frame.saturating_sub(since) >= INVITE_TIMEOUT_FRAMES {
                    self.terminal_effects(
                        Outcome::Failed { error: ERR_INVITE_EXPIRED, hint: None },
                        &id,
                        &friend,
                        BattleRole::Accepter,
                        &mut effects,
                    );
                } else {
                    // The player chose Combatir on another friend's ghost while this invite is
                    // open: end that waiting script instead of stranding it, and keep the invite.
                    if battle_chosen && self.armed.is_some() {
                        self.armed = None;
                        effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                    }
                    self.state = State::Incoming { id, friend, since };
                }
            }
            State::Preparing(mut p) => {
                if obs.prepared {
                    p.wrote_mac = true;
                }
                if p.pending.is_none() && !obs.friend_present {
                    p.pending = Some(Outcome::Failed { error: ERR_FRIEND_LEFT, hint: None });
                }
                let expired = frame.saturating_sub(p.since) >= PREPARE_TIMEOUT_FRAMES;
                if let Some(outcome) = p.pending {
                    if p.event_pushed {
                        if obs.install_ready {
                            effects.push(BattleEffect::Install);
                            if p.role == BattleRole::Accepter || p.role == BattleRole::Inviter {
                                effects.push(BattleEffect::RaiseError);
                            }
                            effects.push(BattleEffect::RestoreMac);
                            self.terminal_effects(outcome, &p.id, &p.friend, p.role, &mut effects);
                        } else if expired {
                            // The event was pushed but the fake table never installed: the game
                            // may sit on its infrared wait screen (B/A do nothing there), so the
                            // page tells the player to tap ATRÁS.
                            effects.push(BattleEffect::Relay {
                                to: p.friend.clone(),
                                message: BattleMessage::Cancel { id: p.id.clone() },
                            });
                            effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                            effects.push(BattleEffect::RestoreMac);
                            let outcome = Outcome::Failed {
                                error: ERR_PREPARE_TIMEOUT,
                                hint: Some(HINT_IR_WAIT),
                            };
                            self.terminal_effects(outcome, &p.id, &p.friend, p.role, &mut effects);
                        } else {
                            self.state = State::Preparing(p);
                        }
                    } else {
                        if p.script_side {
                            effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                        }
                        effects.push(BattleEffect::RestoreMac);
                        self.terminal_effects(outcome, &p.id, &p.friend, p.role, &mut effects);
                    }
                    return effects;
                }
                if expired {
                    // Never ready, never pushed or never installed in time: give up cleanly.
                    effects.push(BattleEffect::Relay {
                        to: p.friend.clone(),
                        message: BattleMessage::Cancel { id: p.id.clone() },
                    });
                    effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                    effects.push(BattleEffect::RestoreMac);
                    let outcome = Outcome::Failed {
                        error: ERR_PREPARE_TIMEOUT,
                        hint: p.event_pushed.then_some(HINT_IR_WAIT),
                    };
                    self.terminal_effects(outcome, &p.id, &p.friend, p.role, &mut effects);
                    return effects;
                }
                if !p.wrote_mac {
                    effects.push(BattleEffect::Prepare);
                }
                if p.wrote_mac && !p.local_ready {
                    let can_ready = if p.script_side { obs.script_active } else { obs.field_ok };
                    if can_ready {
                        effects.push(BattleEffect::Relay {
                            to: p.friend.clone(),
                            message: BattleMessage::Ready { id: p.id.clone() },
                        });
                        p.local_ready = true;
                    }
                }
                let both_ready = p.local_ready && p.peer_ready;
                if both_ready && p.script_side && !p.var_go_sent {
                    effects.push(BattleEffect::SetVarGo(VAR_GO_TRADE));
                    p.var_go_sent = true;
                }
                if both_ready && !p.event_pushed {
                    let can_push = if p.script_side {
                        p.var_go_sent && !obs.script_active && obs.field_ok
                    } else {
                        obs.field_ok
                    };
                    if can_push {
                        effects.push(BattleEffect::PushEvent);
                        p.event_pushed = true;
                    }
                }
                if p.event_pushed && obs.install_ready {
                    effects.push(BattleEffect::Install);
                    let view = BattleView {
                        id: p.id.clone(),
                        role: p.role.label(),
                        partner: p.friend.clone(),
                        phase: "battle",
                        error: None,
                        hint: None,
                    };
                    self.emit_page(view, &mut effects);
                    self.state = State::Link(Linking {
                        id: p.id,
                        friend: p.friend,
                        role: p.role,
                        last_rx: frame,
                        gone_since: None,
                    });
                } else {
                    self.state = State::Preparing(p);
                }
            }
            State::Link(mut link) => {
                let gone_for = if obs.link_active {
                    link.gone_since = None;
                    0
                } else {
                    frame.saturating_sub(*link.gone_since.get_or_insert(frame))
                };
                if gone_for >= LINK_GONE_FRAMES {
                    effects.push(BattleEffect::Relay {
                        to: link.friend.clone(),
                        message: BattleMessage::End { id: link.id.clone() },
                    });
                    effects.push(BattleEffect::RestoreMac);
                    self.terminal_effects(
                        Outcome::Ended,
                        &link.id,
                        &link.friend,
                        link.role,
                        &mut effects,
                    );
                } else if !obs.friend_present {
                    effects.push(BattleEffect::Relay {
                        to: link.friend.clone(),
                        message: BattleMessage::Cancel { id: link.id.clone() },
                    });
                    effects.push(BattleEffect::RaiseError);
                    effects.push(BattleEffect::RestoreMac);
                    self.terminal_effects(
                        Outcome::Failed {
                            error: ERR_FRIEND_LEFT,
                            hint: Some(HINT_LEFT_MOVE),
                        },
                        &link.id,
                        &link.friend,
                        link.role,
                        &mut effects,
                    );
                } else if obs.link_gap
                    || frame.saturating_sub(link.last_rx) >= PACKET_TIMEOUT_FRAMES
                {
                    effects.push(BattleEffect::Relay {
                        to: link.friend.clone(),
                        message: BattleMessage::Cancel { id: link.id.clone() },
                    });
                    effects.push(BattleEffect::RaiseError);
                    effects.push(BattleEffect::RestoreMac);
                    self.terminal_effects(
                        Outcome::Failed {
                            error: ERR_CONNECTION_LOST,
                            hint: Some(HINT_LEFT_MOVE),
                        },
                        &link.id,
                        &link.friend,
                        link.role,
                        &mut effects,
                    );
                } else {
                    self.state = State::Link(link);
                }
            }
        }
        effects
    }

    /// A page command (Accept / Decline / Cancel).
    pub fn command(
        &mut self,
        frame: u64,
        command: BattleCommand,
    ) -> Result<Vec<BattleEffect>, String> {
        let mut effects = Vec::new();
        match command {
            BattleCommand::Accept { id } => match std::mem::replace(&mut self.state, State::Idle) {
                State::Incoming { id: current, friend, .. } if current == id => {
                    effects.push(BattleEffect::Relay {
                        to: friend.clone(),
                        message: BattleMessage::Accept { id: id.clone() },
                    });
                    let view = Self::waiting_view(&id, &friend, BattleRole::Accepter);
                    self.emit_page(view, &mut effects);
                    self.state = State::Preparing(Preparing {
                        id,
                        friend,
                        role: BattleRole::Accepter,
                        script_side: false,
                        since: frame,
                        local_ready: false,
                        peer_ready: false,
                        var_go_sent: false,
                        event_pushed: false,
                        wrote_mac: false,
                        pending: None,
                    });
                    Ok(effects)
                }
                other => {
                    self.state = other;
                    Err("That battle invite is no longer open.".to_string())
                }
            },
            BattleCommand::Decline { id } => match std::mem::replace(&mut self.state, State::Idle) {
                State::Incoming { id: current, friend, .. } if current == id => {
                    effects.push(BattleEffect::Relay {
                        to: friend.clone(),
                        message: BattleMessage::Decline { id: id.clone() },
                    });
                    self.terminal_effects(
                        Outcome::Declined,
                        &id,
                        &friend,
                        BattleRole::Accepter,
                        &mut effects,
                    );
                    Ok(effects)
                }
                other => {
                    self.state = other;
                    Err("That battle invite is no longer open.".to_string())
                }
            },
            BattleCommand::Cancel { id } => {
                let state = std::mem::replace(&mut self.state, State::Idle);
                match state {
                    State::Inviting { id: current, friend, .. } if current == id => {
                        effects.push(BattleEffect::Relay {
                            to: friend.clone(),
                            message: BattleMessage::Cancel { id: id.clone() },
                        });
                        effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                        self.terminal_effects(
                            Outcome::Cancelled,
                            &id,
                            &friend,
                            BattleRole::Inviter,
                            &mut effects,
                        );
                        Ok(effects)
                    }
                    State::Incoming { id: current, friend, .. } if current == id => {
                        effects.push(BattleEffect::Relay {
                            to: friend.clone(),
                            message: BattleMessage::Decline { id: id.clone() },
                        });
                        self.terminal_effects(
                            Outcome::Declined,
                            &id,
                            &friend,
                            BattleRole::Accepter,
                            &mut effects,
                        );
                        Ok(effects)
                    }
                    State::Preparing(mut p) if p.id == id => {
                        if p.event_pushed {
                            p.pending = Some(Outcome::Cancelled);
                            self.state = State::Preparing(p);
                            Ok(effects)
                        } else {
                            effects.push(BattleEffect::Relay {
                                to: p.friend.clone(),
                                message: BattleMessage::Cancel { id: p.id.clone() },
                            });
                            if p.script_side {
                                effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                            }
                            effects.push(BattleEffect::RestoreMac);
                            self.terminal_effects(
                                Outcome::Cancelled,
                                &p.id,
                                &p.friend,
                                p.role,
                                &mut effects,
                            );
                            Ok(effects)
                        }
                    }
                    State::Link(link) if link.id == id => {
                        effects.push(BattleEffect::Relay {
                            to: link.friend.clone(),
                            message: BattleMessage::Cancel { id: link.id.clone() },
                        });
                        effects.push(BattleEffect::RaiseError);
                        effects.push(BattleEffect::RestoreMac);
                        self.terminal_effects(
                            Outcome::Cancelled,
                            &link.id,
                            &link.friend,
                            link.role,
                            &mut effects,
                        );
                        Ok(effects)
                    }
                    other => {
                        self.state = other;
                        Err("There is no battle to cancel.".to_string())
                    }
                }
            }
        }
    }

    /// One relay battle message from `from`.
    pub fn receive(
        &mut self,
        frame: u64,
        from: &str,
        message: BattleMessage,
    ) -> Vec<BattleEffect> {
        let mut effects = Vec::new();
        match message {
            BattleMessage::Invite { id } => {
                let state = std::mem::replace(&mut self.state, State::Idle);
                match state {
                    State::Idle => {
                        self.state = State::Incoming {
                            id: id.clone(),
                            friend: from.to_string(),
                            since: frame,
                        };
                        let view = Self::incoming_view(&id, from);
                        self.emit_page(view, &mut effects);
                    }
                    State::Incoming { id: current, friend, since } if current == id => {
                        self.state = State::Incoming { id: current, friend, since };
                    }
                    State::Inviting { id: current, friend, since } if current == id => {
                        self.state = State::Inviting { id: current, friend, since };
                    }
                    other => {
                        self.state = other;
                        effects.push(BattleEffect::Relay {
                            to: from.to_string(),
                            message: BattleMessage::Decline { id },
                        });
                    }
                }
            }
            BattleMessage::Accept { id } => {
                let state = std::mem::replace(&mut self.state, State::Idle);
                match state {
                    State::Inviting { id: current, friend, .. } if current == id => {
                        self.state = State::Preparing(Preparing {
                            id,
                            friend,
                            role: BattleRole::Inviter,
                            script_side: true,
                            since: frame,
                            local_ready: false,
                            peer_ready: false,
                            var_go_sent: false,
                            event_pushed: false,
                            wrote_mac: false,
                            pending: None,
                        });
                    }
                    other => self.state = other,
                }
            }
            BattleMessage::Decline { id } => {
                let state = std::mem::replace(&mut self.state, State::Idle);
                match state {
                    State::Inviting { id: current, friend, .. } if current == id => {
                        effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                        self.terminal_effects(
                            Outcome::Declined,
                            &id,
                            &friend,
                            BattleRole::Inviter,
                            &mut effects,
                        );
                    }
                    State::Preparing(mut p) if p.id == id => {
                        if p.event_pushed {
                            p.pending = Some(Outcome::Cancelled);
                            self.state = State::Preparing(p);
                        } else {
                            if p.script_side {
                                effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                            }
                            effects.push(BattleEffect::RestoreMac);
                            self.terminal_effects(
                                Outcome::Cancelled,
                                &p.id,
                                &p.friend,
                                p.role,
                                &mut effects,
                            );
                        }
                    }
                    other => self.state = other,
                }
            }
            BattleMessage::Ready { id } => {
                let state = std::mem::replace(&mut self.state, State::Idle);
                match state {
                    State::Preparing(mut p) if p.id == id => {
                        p.peer_ready = true;
                        self.state = State::Preparing(p);
                    }
                    other => self.state = other,
                }
            }
            BattleMessage::Cancel { id } => {
                let state = std::mem::replace(&mut self.state, State::Idle);
                match state {
                    State::Inviting { id: current, friend, .. } if current == id => {
                        effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                        self.terminal_effects(
                            Outcome::Cancelled,
                            &id,
                            &friend,
                            BattleRole::Inviter,
                            &mut effects,
                        );
                    }
                    State::Incoming { id: current, friend, .. } if current == id => {
                        self.terminal_effects(
                            Outcome::Cancelled,
                            &id,
                            &friend,
                            BattleRole::Accepter,
                            &mut effects,
                        );
                    }
                    State::Preparing(mut p) if p.id == id => {
                        if p.event_pushed {
                            p.pending = Some(Outcome::Cancelled);
                            self.state = State::Preparing(p);
                        } else {
                            if p.script_side {
                                effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                            }
                            effects.push(BattleEffect::RestoreMac);
                            self.terminal_effects(
                                Outcome::Cancelled,
                                &p.id,
                                &p.friend,
                                p.role,
                                &mut effects,
                            );
                        }
                    }
                    State::Link(link) if link.id == id => {
                        effects.push(BattleEffect::RaiseError);
                        effects.push(BattleEffect::RestoreMac);
                        self.terminal_effects(
                            Outcome::Cancelled,
                            &link.id,
                            &link.friend,
                            link.role,
                            &mut effects,
                        );
                    }
                    other => self.state = other,
                }
            }
            BattleMessage::Pkt { id, seq: _, hex } => {
                let state = std::mem::replace(&mut self.state, State::Idle);
                match state {
                    State::Link(mut link) if link.id == id && link.friend == from => {
                        let valid = hex_decode(&hex)
                            .is_ok_and(|bytes| bytes.len() == PACKET_SIZE);
                        if valid {
                            link.last_rx = frame;
                        }
                        self.state = State::Link(link);
                    }
                    other => self.state = other,
                }
            }
            BattleMessage::End { id } => {
                let state = std::mem::replace(&mut self.state, State::Idle);
                match state {
                    State::Inviting { id: current, friend, .. } if current == id => {
                        effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                        self.terminal_effects(
                            Outcome::Cancelled,
                            &id,
                            &friend,
                            BattleRole::Inviter,
                            &mut effects,
                        );
                    }
                    State::Preparing(mut p) if p.id == id => {
                        if p.event_pushed {
                            p.pending = Some(Outcome::Cancelled);
                            self.state = State::Preparing(p);
                        } else {
                            if p.script_side {
                                effects.push(BattleEffect::SetVarGo(VAR_GO_CANCEL));
                            }
                            effects.push(BattleEffect::RestoreMac);
                            self.terminal_effects(
                                Outcome::Cancelled,
                                &p.id,
                                &p.friend,
                                p.role,
                                &mut effects,
                            );
                        }
                    }
                    // A clean end from the peer while our game is still in the link: let our own
                    // link-end detection (or the packet timeout) finish it.
                    other => self.state = other,
                }
            }
        }
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs() -> BattleObservation {
        BattleObservation {
            friend_present: true,
            script_active: false,
            script_choice: 0,
            field_ok: true,
            prepared: true,
            install_ready: false,
            link_active: true,
            link_gap: false,
        }
    }

    fn menu() -> BattleObservation {
        BattleObservation {
            script_active: true,
            script_choice: CHOICE_BATTLE,
            ..obs()
        }
    }

    fn relay(to: &str, message: BattleMessage) -> BattleEffect {
        BattleEffect::Relay {
            to: to.to_string(),
            message,
        }
    }

    fn page(effects: &[BattleEffect]) -> Vec<&BattleView> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                BattleEffect::Page(view) => Some(view),
                _ => None,
            })
            .collect()
    }

    /// Drive an inviter from the ghost's Combatir to the installed link.
    #[test]
    fn talking_to_a_ghost_is_off_from_the_go_until_the_link_ends() {
        // Between the menu script's end and the IR event the player is free in the field: A on
        // the ghost would open the menu again and stop the battle from starting.
        let mut session = BattleSession::new();
        assert!(!session.blocks_trigger(), "idle");
        session.on_poked("ana");
        session.tick(1, &menu(), "b1");
        assert!(!session.blocks_trigger(), "inviting: our own script is waiting");
        session.receive(2, "ana", BattleMessage::Accept { id: "b1".into() });
        session.tick(3, &menu(), "b1");
        session.receive(4, "ana", BattleMessage::Ready { id: "b1".into() });
        session.tick(5, &menu(), "b1");
        assert!(session.blocks_trigger(), "preparing the event");
        let mut linked = BattleSession::new();
        inviter_to_link(&mut linked);
        assert!(linked.blocks_trigger(), "in the link");
        // An incoming invite stays answerable by talking to the friend's ghost.
        let mut incoming = BattleSession::new();
        incoming.receive(1, "ana", BattleMessage::Invite { id: "b9".into() });
        assert!(!incoming.blocks_trigger());
    }

    fn inviter_to_link(session: &mut BattleSession) {
        session.on_poked("ana");
        assert!(!session.tick(1, &menu(), "b1").is_empty());
        assert!(session
            .receive(2, "ana", BattleMessage::Accept { id: "b1".into() })
            .is_empty());
        let ready = session.tick(3, &menu(), "b1");
        assert!(
            ready.contains(&relay("ana", BattleMessage::Ready { id: "b1".into() })),
            "{ready:?}"
        );
        session.receive(4, "ana", BattleMessage::Ready { id: "b1".into() });
        let go = session.tick(5, &menu(), "b1");
        assert!(go.contains(&BattleEffect::SetVarGo(VAR_GO_TRADE)), "{go:?}");
        let pushed = session.tick(6, &obs(), "b1");
        assert!(pushed.contains(&BattleEffect::PushEvent), "{pushed:?}");
        let installed = session.tick(
            7,
            &BattleObservation {
                install_ready: true,
                ..obs()
            },
            "b1",
        );
        assert!(installed.contains(&BattleEffect::Install), "{installed:?}");
        assert!(installed.contains(&BattleEffect::Page(BattleView {
            id: "b1".into(),
            role: "inviter",
            partner: "ana".into(),
            phase: "battle",
            error: None,
            hint: None,
        })));
    }

    #[test]
    fn the_roles_are_netid_zero_for_the_inviter_and_one_for_the_accepter() {
        assert_eq!(BattleRole::Inviter.net_id(), 0);
        assert_eq!(BattleRole::Inviter.peer_net_id(), 1);
        assert_eq!(BattleRole::Accepter.net_id(), 1);
        assert_eq!(BattleRole::Accepter.peer_net_id(), 0);
    }

    #[test]
    fn the_inviter_sends_an_invite_from_the_script_and_starts_when_both_are_ready() {
        let mut session = BattleSession::new();
        session.on_poked("ana");
        let effects = session.tick(1, &menu(), "b1");
        assert_eq!(
            effects,
            vec![
                relay("ana", BattleMessage::Invite { id: "b1".into() }),
                BattleEffect::Page(BattleView {
                    id: "b1".into(),
                    role: "inviter",
                    partner: "ana".into(),
                    phase: "waiting",
                    error: None,
                    hint: None,
                }),
            ]
        );
        assert_eq!(session.view().map(|v| v.phase), Some("waiting"));

        // Accepted: wait for both ready, then set VAR_GO=1, wait for the script to halt and the
        // field gate, push the event, then install as soon as the RAM conditions hold.
        let accepted = session.receive(2, "ana", BattleMessage::Accept { id: "b1".into() });
        assert!(accepted.is_empty(), "{accepted:?}");
        let ready = session.tick(3, &menu(), "b1");
        assert_eq!(ready, vec![relay("ana", BattleMessage::Ready { id: "b1".into() })]);
        // Peer ready: the script side writes VAR_GO=1.
        session.receive(4, "ana", BattleMessage::Ready { id: "b1".into() });
        let go = session.tick(5, &menu(), "b1");
        assert!(go.contains(&BattleEffect::SetVarGo(VAR_GO_TRADE)), "{go:?}");
        // The script is still active: do not push the event yet.
        assert!(!session.tick(6, &menu(), "b1").contains(&BattleEffect::PushEvent));
        // Script gone and field gate open: push the event once.
        let pushed = session.tick(7, &obs(), "b1");
        assert!(pushed.contains(&BattleEffect::PushEvent), "{pushed:?}");
        assert!(!session.tick(8, &obs(), "b1").contains(&BattleEffect::PushEvent));
        // Not yet at the IR wait screen: no install.
        assert!(!session.tick(8, &obs(), "b1").contains(&BattleEffect::Install));
        let installed = session.tick(
            9,
            &BattleObservation {
                install_ready: true,
                ..obs()
            },
            "b1",
        );
        assert!(installed.contains(&BattleEffect::Install), "{installed:?}");
        let card = page(&installed);
        assert_eq!(card[0].phase, "battle");
        assert_eq!(session.linking(), Some(("b1", "ana", BattleRole::Inviter)));
    }

    #[test]
    fn the_binder_accepts_and_pushes_the_event_when_both_are_ready_and_in_field() {
        let mut session = BattleSession::new();
        let invited = session.receive(1, "ana", BattleMessage::Invite { id: "b2".into() });
        assert_eq!(page(&invited).len(), 1);
        assert_eq!(page(&invited)[0].phase, "invited");
        assert_eq!(page(&invited)[0].role, "accepter");

        let accepted = session
            .command(2, BattleCommand::Accept { id: "b2".into() })
            .expect("accept");
        assert_eq!(
            accepted,
            vec![
                relay("ana", BattleMessage::Accept { id: "b2".into() }),
                BattleEffect::Page(BattleView {
                    id: "b2".into(),
                    role: "accepter",
                    partner: "ana".into(),
                    phase: "waiting",
                    error: None,
                    hint: None,
                }),
            ]
        );
        // Field closed: prepare is requested, nothing else happens.
        let closed = BattleObservation {
            field_ok: false,
            prepared: false,
            ..obs()
        };
        let effects = session.tick(3, &closed, "b2");
        assert!(effects.contains(&BattleEffect::Prepare), "{effects:?}");
        assert!(!effects.contains(&BattleEffect::PushEvent));
        // Field opens, pre-event writes done: ready; peer ready: push the event (no VAR_GO:
        // this side has no script) and install.
        let ready = session.tick(4, &obs(), "b2");
        assert!(ready.contains(&relay("ana", BattleMessage::Ready { id: "b2".into() })));
        session.receive(5, "ana", BattleMessage::Ready { id: "b2".into() });
        let pushed = session.tick(6, &obs(), "b2");
        assert!(pushed.contains(&BattleEffect::PushEvent), "{pushed:?}");
        assert!(!pushed.iter().any(|e| matches!(e, BattleEffect::SetVarGo(_))));
        let installed = session.tick(
            7,
            &BattleObservation {
                install_ready: true,
                ..obs()
            },
            "b2",
        );
        assert!(installed.contains(&BattleEffect::Install));
        assert_eq!(session.linking(), Some(("b2", "ana", BattleRole::Accepter)));
    }

    #[test]
    fn talking_and_combatir_while_an_invite_is_open_accepts_it() {
        let mut session = BattleSession::new();
        session.receive(1, "ana", BattleMessage::Invite { id: "b3".into() });
        session.on_poked("ana");
        let accepted = session.tick(2, &menu(), "unused");
        assert!(accepted.contains(&relay("ana", BattleMessage::Accept { id: "b3".into() })));
        assert!(!accepted.iter().any(|e| matches!(
            e,
            BattleEffect::Relay { message: BattleMessage::Invite { .. }, .. }
        )));
        // A ghost of another friend does not accept ana's invite (the invite stays open).
        let mut other = BattleSession::new();
        other.receive(1, "ana", BattleMessage::Invite { id: "b4".into() });
        other.on_poked("bea");
        let effects = other.tick(2, &menu(), "b5");
        assert!(!effects.iter().any(|e| matches!(
            e,
            BattleEffect::Relay { message: BattleMessage::Accept { .. }, .. }
        )));
        assert_eq!(other.view().map(|v| v.phase), Some("invited"));
    }

    #[test]
    fn decline_and_cancel_end_the_session_and_restore_the_mac() {
        // Rejecting an incoming invite.
        let mut session = BattleSession::new();
        session.receive(1, "ana", BattleMessage::Invite { id: "b6".into() });
        let declined = session
            .command(2, BattleCommand::Decline { id: "b6".into() })
            .expect("decline");
        assert!(declined.contains(&relay("ana", BattleMessage::Decline { id: "b6".into() })));
        assert_eq!(session.view().map(|v| v.phase), Some("declined"));
        assert!(!session.is_active());

        // The inviter learns of the decline: the waiting script ends with VAR_GO=2.
        let mut inviter = BattleSession::new();
        inviter.on_poked("ana");
        inviter.tick(1, &menu(), "b7");
        let effects = inviter.receive(2, "ana", BattleMessage::Decline { id: "b7".into() });
        assert!(effects.contains(&BattleEffect::SetVarGo(VAR_GO_CANCEL)), "{effects:?}");
        assert_eq!(inviter.view().map(|v| v.phase), Some("declined"));

        // Page Cancel before the event is pushed: cancel relay, script ends, no isError.
        let mut waiting = BattleSession::new();
        waiting.on_poked("ana");
        waiting.tick(1, &menu(), "b8");
        let cancelled = waiting
            .command(2, BattleCommand::Cancel { id: "b8".into() })
            .expect("cancel");
        assert!(cancelled.contains(&relay("ana", BattleMessage::Cancel { id: "b8".into() })));
        assert!(cancelled.contains(&BattleEffect::SetVarGo(VAR_GO_CANCEL)));
        assert!(!cancelled.contains(&BattleEffect::RaiseError));
        assert_eq!(waiting.view().map(|v| v.phase), Some("cancelled"));

        // Cancel in the running link: relay cancel, isError TRUE, MAC restored.
        let mut link = BattleSession::new();
        inviter_to_link(&mut link);
        let cancelled = link
            .command(3, BattleCommand::Cancel { id: "b1".into() })
            .expect("cancel link");
        assert!(cancelled.contains(&relay("ana", BattleMessage::Cancel { id: "b1".into() })));
        assert!(cancelled.contains(&BattleEffect::RaiseError));
        assert!(cancelled.contains(&BattleEffect::RestoreMac));
        assert_eq!(link.view().map(|v| v.phase), Some("cancelled"));

        // The page cannot accept or cancel something that is not open.
        assert!(link.command(4, BattleCommand::Accept { id: "nope".into() }).is_err());
        assert!(link.command(4, BattleCommand::Cancel { id: "nope".into() }).is_err());
    }

    #[test]
    fn the_invite_times_out_or_fails_when_the_friend_leaves() {
        let mut session = BattleSession::new();
        session.on_poked("ana");
        session.tick(0, &menu(), "b9");
        let early = session.tick(INVITE_TIMEOUT_FRAMES - 1, &obs(), "b9");
        assert!(early.is_empty(), "{early:?}");
        let timed_out = session.tick(INVITE_TIMEOUT_FRAMES, &obs(), "b9");
        assert!(timed_out.contains(&BattleEffect::SetVarGo(VAR_GO_CANCEL)));
        let card = page(&timed_out);
        assert_eq!(card[0].phase, "failed");
        assert_eq!(card[0].error.as_deref(), Some(ERR_NO_ANSWER));
        assert!(!timed_out.contains(&BattleEffect::RaiseError));

        let mut left = BattleSession::new();
        left.on_poked("ana");
        left.tick(0, &menu(), "b10");
        let gone = left.tick(1, &BattleObservation { friend_present: false, ..obs() }, "b10");
        assert!(gone.contains(&BattleEffect::SetVarGo(VAR_GO_CANCEL)));
        assert_eq!(page(&gone)[0].error.as_deref(), Some(ERR_FRIEND_LEFT));

        // An incoming invite nobody answers expires too.
        let mut incoming = BattleSession::new();
        incoming.receive(0, "ana", BattleMessage::Invite { id: "b11".into() });
        let expired = incoming.tick(INVITE_TIMEOUT_FRAMES, &obs(), "b11");
        assert_eq!(page(&expired)[0].error.as_deref(), Some(ERR_INVITE_EXPIRED));
    }

    #[test]
    fn a_peer_cancel_before_or_after_install_raises_the_error_only_when_the_link_exists() {
        // Before the event: script ends, MAC restored if it was written, no isError.
        let mut waiting = BattleSession::new();
        waiting.on_poked("ana");
        waiting.tick(1, &menu(), "b12");
        waiting.receive(2, "ana", BattleMessage::Accept { id: "b12".into() });
        waiting.tick(3, &menu(), "b12"); // obs.prepared true records that the MAC was written
        let cancelled = waiting.receive(4, "ana", BattleMessage::Cancel { id: "b12".into() });
        assert!(cancelled.contains(&BattleEffect::SetVarGo(VAR_GO_CANCEL)), "{cancelled:?}");
        assert!(!cancelled.contains(&BattleEffect::RaiseError));
        assert_eq!(waiting.view().map(|v| v.phase), Some("cancelled"));

        // After install: isError TRUE and the MAC back.
        let mut link = BattleSession::new();
        inviter_to_link(&mut link);
        let cancelled = link.receive(5, "ana", BattleMessage::Cancel { id: "b1".into() });
        assert!(cancelled.contains(&BattleEffect::RaiseError));
        assert!(cancelled.contains(&BattleEffect::RestoreMac));
        assert!(!cancelled.iter().any(|e| matches!(e, BattleEffect::Relay { .. })));
        assert_eq!(link.view().map(|v| v.phase), Some("cancelled"));
    }

    #[test]
    fn a_lasting_gap_in_the_peer_packets_ends_the_link_like_a_lost_connection() {
        // A packet lost on a relay reconnect never arrives: later ones cannot be delivered, yet
        // they keep coming. The runtime reports a gap that lasted LINK_GAP_FRAMES.
        let mut session = BattleSession::new();
        inviter_to_link(&mut session);
        let lost = session.tick(20, &BattleObservation { link_gap: true, ..obs() }, "b1");
        assert!(lost.contains(&BattleEffect::RaiseError));
        assert!(lost.contains(&BattleEffect::RestoreMac));
        let card = page(&lost);
        assert_eq!(card[0].phase, "failed");
        assert_eq!(card[0].error.as_deref(), Some(ERR_CONNECTION_LOST));
        assert!(session.linking().is_none());
    }

    #[test]
    fn losing_the_friend_or_silence_during_the_link_raises_is_error_and_the_move_hint() {
        // Friend left the room while the link runs.
        let mut left = BattleSession::new();
        inviter_to_link(&mut left);
        let lost = left.tick(20, &BattleObservation { friend_present: false, ..obs() }, "b1");
        assert!(lost.contains(&BattleEffect::RaiseError));
        assert!(lost.contains(&BattleEffect::RestoreMac));
        let card = page(&lost);
        assert_eq!(card[0].phase, "failed");
        assert_eq!(card[0].error.as_deref(), Some(ERR_FRIEND_LEFT));
        assert_eq!(card[0].hint.as_deref(), Some(HINT_LEFT_MOVE));
        assert_eq!(HINT_LEFT_MOVE, "Your friend left — choose a move to leave the battle");

        // No peer packets for PACKET_TIMEOUT_FRAMES.
        let mut quiet = BattleSession::new();
        inviter_to_link(&mut quiet);
        assert!(quiet.tick(PACKET_TIMEOUT_FRAMES - 1, &obs(), "b1").is_empty());
        let packet = BattleMessage::Pkt {
            id: "b1".into(),
            seq: 0,
            hex: "00".repeat(PACKET_SIZE),
        };
        let received = quiet.receive(PACKET_TIMEOUT_FRAMES, "ana", packet.clone());
        assert!(received.is_empty());
        assert!(quiet.tick(PACKET_TIMEOUT_FRAMES + 10, &obs(), "b1").is_empty());
        let timed_out = quiet.tick(2 * PACKET_TIMEOUT_FRAMES + 10, &obs(), "b1");
        assert!(timed_out.contains(&BattleEffect::RaiseError));
        assert!(timed_out.contains(&BattleEffect::RestoreMac));
        let card = page(&timed_out);
        assert_eq!(card[0].error.as_deref(), Some(ERR_CONNECTION_LOST));
        assert_eq!(card[0].hint.as_deref(), Some(HINT_LEFT_MOVE));
        // Packets for another battle id do not keep the link alive.
        let mut other_id = BattleSession::new();
        inviter_to_link(&mut other_id);
        other_id.receive(
            PACKET_TIMEOUT_FRAMES,
            "ana",
            BattleMessage::Pkt {
                id: "wrong".into(),
                seq: 0,
                hex: "00".repeat(PACKET_SIZE),
            },
        );
        let timed_out = other_id.tick(2 * PACKET_TIMEOUT_FRAMES + 1, &obs(), "b1");
        assert!(page(&timed_out)[0].error.as_deref() == Some(ERR_CONNECTION_LOST));
    }

    #[test]
    fn the_clean_end_sends_end_restores_the_mac_and_ignores_a_peer_end_while_running() {
        let mut session = BattleSession::new();
        inviter_to_link(&mut session);
        // A peer end does not abort our still-running link.
        let ignored = session.receive(10, "ana", BattleMessage::End { id: "b1".into() });
        assert!(ignored.is_empty());
        assert!(session.linking().is_some());
        // One frame without the link is not an end (the net state may flicker while it changes).
        let gone = BattleObservation { link_active: false, ..obs() };
        assert!(session.tick(11, &gone, "b1").is_empty());
        assert!(session.linking().is_some());
        // Our game left the link (pNet etc. gone) for LINK_GONE_FRAMES: send end, restore MAC,
        // page ended.
        for frame in 12..11 + LINK_GONE_FRAMES {
            assert!(session.tick(frame, &gone, "b1").is_empty(), "frame {frame}");
        }
        let ended = session.tick(11 + LINK_GONE_FRAMES, &gone, "b1");
        assert_eq!(
            ended,
            vec![
                relay("ana", BattleMessage::End { id: "b1".into() }),
                BattleEffect::RestoreMac,
                BattleEffect::Page(BattleView {
                    id: "b1".into(),
                    role: "inviter",
                    partner: "ana".into(),
                    phase: "ended",
                    error: None,
                    hint: None,
                }),
            ]
        );
        assert!(!session.is_active());
    }

    #[test]
    fn the_battle_messages_round_trip_with_battle_kind_id_and_packet_fields() {
        let id = "b123";
        let messages = vec![
            BattleMessage::Invite { id: id.into() },
            BattleMessage::Accept { id: id.into() },
            BattleMessage::Decline { id: id.into() },
            BattleMessage::Cancel { id: id.into() },
            BattleMessage::Ready { id: id.into() },
            BattleMessage::Pkt {
                id: id.into(),
                seq: 7,
                hex: "ab".repeat(PACKET_SIZE),
            },
            BattleMessage::End { id: id.into() },
        ];
        let kinds: Vec<&str> = messages.iter().map(BattleMessage::kind).collect();
        assert_eq!(
            kinds,
            vec!["invite", "accept", "decline", "cancel", "ready", "pkt", "end"]
        );
        for message in messages {
            let body = message.to_body();
            let battle = body.get("battle").expect("battle key");
            assert_eq!(battle["kind"], message.kind());
            assert_eq!(battle["id"], id);
            assert_eq!(BattleMessage::from_body(&body), Some(message));
        }
        let pkt = BattleMessage::Pkt {
            id: id.into(),
            seq: 7,
            hex: "ab".repeat(PACKET_SIZE),
        };
        let body = pkt.to_body();
        assert_eq!(body["battle"]["seq"], 7);
        assert_eq!(body["battle"]["hex"].as_str().map(str::len), Some(200));
        // Malformed bodies are refused.
        for bad in [
            json!({}),
            json!({ "trade": { "kind": "invite", "id": "b1" } }),
            json!({ "battle": { "kind": "invite" } }),
            json!({ "battle": { "kind": "invite", "id": "" } }),
            json!({ "battle": { "kind": "nope", "id": "b1" } }),
            json!({ "battle": { "kind": "pkt", "id": "b1", "seq": "x", "hex": "00" } }),
        ] {
            assert_eq!(BattleMessage::from_body(&bad), None, "{bad}");
        }
    }

    #[test]
    fn talking_to_another_friends_ghost_with_an_invite_open_releases_the_script() {
        // B1a: beto's invite is open and the player chooses Combatir on carla's ghost: carla's
        // waiting script must end (VAR_GO=2) while beto's invite stays answerable.
        let mut session = BattleSession::new();
        session.receive(1, "beto", BattleMessage::Invite { id: "b1".into() });
        session.on_poked("carla");
        let effects = session.tick(2, &menu(), "b2");
        assert!(
            effects.contains(&BattleEffect::SetVarGo(VAR_GO_CANCEL)),
            "{effects:?}"
        );
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, BattleEffect::Relay { .. })),
            "{effects:?}"
        );
        assert_eq!(session.view().map(|v| v.phase), Some("invited"));
        assert_eq!(session.view().map(|v| v.partner.as_str()), Some("beto"));
        assert!(session.is_active());
        // Talking to beto's ghost afterwards still accepts beto's invite.
        session.on_poked("beto");
        let accepted = session.tick(3, &menu(), "b3");
        assert!(
            accepted.contains(&relay("beto", BattleMessage::Accept { id: "b1".into() })),
            "{accepted:?}"
        );
    }

    #[test]
    fn preparing_times_out_with_a_cancel_restore_and_the_ir_wait_hint() {
        // B1b: accepted, never ready -> by the deadline the script is released, the MAC is
        // restored, the friend is told and ghost talk is back.
        let mut session = BattleSession::new();
        session.on_poked("ana");
        session.tick(1, &menu(), "b1");
        session.receive(2, "ana", BattleMessage::Accept { id: "b1".into() });
        let deadline = 2 + PREPARE_TIMEOUT_FRAMES;
        let early = session.tick(deadline - 1, &menu(), "b1");
        assert!(
            !early.contains(&BattleEffect::SetVarGo(VAR_GO_CANCEL)),
            "{early:?}"
        );
        assert_eq!(session.view().map(|v| v.phase), Some("waiting"));
        let expired = session.tick(deadline, &menu(), "b1");
        assert!(
            expired.contains(&relay("ana", BattleMessage::Cancel { id: "b1".into() })),
            "{expired:?}"
        );
        assert!(expired.contains(&BattleEffect::SetVarGo(VAR_GO_CANCEL)), "{expired:?}");
        assert!(expired.contains(&BattleEffect::RestoreMac), "{expired:?}");
        let card = page(&expired);
        assert_eq!(card[0].phase, "failed");
        assert_eq!(card[0].error.as_deref(), Some(ERR_PREPARE_TIMEOUT));
        assert!(!expired.contains(&BattleEffect::RaiseError));
        assert!(!session.blocks_trigger());
        assert!(!session.is_active());
    }

    #[test]
    fn preparing_times_out_after_the_event_push_with_the_ir_wait_hint() {
        // B1b: the event was pushed but the fake table never installed: same exit by the deadline
        // and the page hint tells the player to tap ATRÁS on the game's wait screen.
        let mut session = BattleSession::new();
        session.on_poked("ana");
        session.tick(1, &menu(), "b1");
        session.receive(2, "ana", BattleMessage::Accept { id: "b1".into() });
        session.tick(3, &menu(), "b1");
        session.receive(4, "ana", BattleMessage::Ready { id: "b1".into() });
        let go = session.tick(5, &menu(), "b1");
        assert!(go.contains(&BattleEffect::SetVarGo(VAR_GO_TRADE)), "{go:?}");
        let pushed = session.tick(6, &obs(), "b1");
        assert!(pushed.contains(&BattleEffect::PushEvent), "{pushed:?}");
        let deadline = 2 + PREPARE_TIMEOUT_FRAMES;
        let early = session.tick(deadline - 1, &obs(), "b1");
        assert!(
            !early.iter().any(|e| matches!(e, BattleEffect::Relay { .. })),
            "{early:?}"
        );
        let expired = session.tick(deadline, &obs(), "b1");
        assert!(
            expired.contains(&relay("ana", BattleMessage::Cancel { id: "b1".into() })),
            "{expired:?}"
        );
        assert!(expired.contains(&BattleEffect::SetVarGo(VAR_GO_CANCEL)), "{expired:?}");
        assert!(expired.contains(&BattleEffect::RestoreMac), "{expired:?}");
        let card = page(&expired);
        assert_eq!(card[0].phase, "failed");
        assert_eq!(card[0].error.as_deref(), Some(ERR_PREPARE_TIMEOUT));
        assert_eq!(card[0].hint.as_deref(), Some(HINT_IR_WAIT));
        assert!(!expired.contains(&BattleEffect::RaiseError));
        assert!(!session.blocks_trigger());
    }

    #[test]
    fn cancel_right_after_prepare_restores_the_mac_before_prepared_is_observed() {
        // B2: Cancel between Prepare's RAM writes and the next tick used to skip RestoreMac
        // because wrote_mac was not known yet; every terminal exit emits it regardless.
        let mut session = BattleSession::new();
        session.receive(1, "ana", BattleMessage::Invite { id: "b1".into() });
        session
            .command(2, BattleCommand::Accept { id: "b1".into() })
            .expect("accept");
        let prepare = session.tick(
            3,
            &BattleObservation {
                prepared: false,
                ..obs()
            },
            "b1",
        );
        assert!(prepare.contains(&BattleEffect::Prepare), "{prepare:?}");
        let cancelled = session
            .command(4, BattleCommand::Cancel { id: "b1".into() })
            .expect("cancel");
        assert!(
            cancelled.contains(&relay("ana", BattleMessage::Cancel { id: "b1".into() })),
            "{cancelled:?}"
        );
        assert!(cancelled.contains(&BattleEffect::RestoreMac), "{cancelled:?}");
        assert!(
            !cancelled
                .iter()
                .any(|e| matches!(e, BattleEffect::SetVarGo(_))),
            "{cancelled:?}"
        );
        assert_eq!(session.view().map(|v| v.phase), Some("cancelled"));
    }

    #[test]
    fn a_peer_decline_or_cancel_in_preparing_ends_it_like_a_local_cancel() {
        // B2: peer Decline/Cancel during Preparing ends the waiting script and restores the MAC.
        for message in [
            BattleMessage::Decline { id: "b1".into() },
            BattleMessage::Cancel { id: "b1".into() },
        ] {
            let mut session = BattleSession::new();
            session.on_poked("ana");
            session.tick(1, &menu(), "b1");
            session.receive(2, "ana", BattleMessage::Accept { id: "b1".into() });
            let effects = session.receive(3, "ana", message.clone());
            assert!(
                effects.contains(&BattleEffect::SetVarGo(VAR_GO_CANCEL)),
                "{message:?}: {effects:?}"
            );
            assert!(effects.contains(&BattleEffect::RestoreMac), "{message:?}: {effects:?}");
            assert!(
                !effects.iter().any(|e| matches!(e, BattleEffect::Relay { .. })),
                "{message:?}: {effects:?}"
            );
            assert!(!effects.contains(&BattleEffect::RaiseError), "{message:?}");
            assert_eq!(session.view().map(|v| v.phase), Some("cancelled"));
            assert!(!session.is_active());
        }
        // The Binder-accepting side has no waiting script: restore and page, no VAR_GO write.
        let mut session = BattleSession::new();
        session.receive(1, "ana", BattleMessage::Invite { id: "b2".into() });
        session
            .command(2, BattleCommand::Accept { id: "b2".into() })
            .expect("accept");
        let effects = session.receive(3, "ana", BattleMessage::Decline { id: "b2".into() });
        assert!(effects.contains(&BattleEffect::RestoreMac), "{effects:?}");
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, BattleEffect::SetVarGo(_))),
            "{effects:?}"
        );
        assert_eq!(session.view().map(|v| v.phase), Some("cancelled"));
    }
}
