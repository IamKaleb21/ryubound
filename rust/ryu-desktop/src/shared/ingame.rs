//! The in-game trade flow (step 3): the one-frame ghost trigger, the script variable bridge, the
//! received-Pokémon scan and the written/fallback decision.
//!
//! Everything here is pure and unit-tested; the emulator thread only maps the decisions to RAM
//! writes and to the step-1 trade engine (protocol, journal, executor untouched).

use crate::emu::ram::{self, DS_RAM_END, DS_RAM_START, PartyLayout, RamSource, RamView};
use crate::trade::executor::{DUPLICATE_ERROR, WritePlan, ZoneTable};
use crate::trade::journal::{Entry, JournalPhase};
use crate::trade::protocol::{Phase, Role};

use super::ghost::RamWrite;
use super::link_contract::{
    self, CHOICE_BATTLE, CHOICE_TRADE, OfferRecord, TRADE_SCRIPT_ID, VAR_CHOICE, VAR_GO,
    VAR_GO_CANCEL, VAR_GO_TRADE, VAR_PICKED, VAR_SLOT,
};
use super::pos::LocalPlayer;

/// The sentinel grid tile (`(200, 200)`).
pub const SENTINEL_GRID: (u16, u16) = (200, 200);
/// Frames the poked ghost stays in the tile after the A frame N. The game builds the trade
/// ScriptWork while running frame N+1 and restoring the grid before N+1 aborts the interaction
/// (link-spike.md, spike 4), so the ghost is restored before frame N+2, script or not.
pub const TRIGGER_WAIT_FRAMES: u64 = 1;
/// Frames the armed bridge waits to see the trade script (a missed interaction disarms it sooner
/// through [`TriggerEvent::Missed`]; this only bounds a lost event).
pub const ARM_WAIT_FRAMES: u64 = 30;
/// The script id the ROM patch gives ghost NPCs (none: talking to them does nothing).
pub const GHOST_SCRIPT_ID: u16 = 0;
/// Frames the in-game negotiation may wait for the friend (~120 s at 60 fps).
pub const WAIT_TIMEOUT_FRAMES: u64 = 7200;
/// Frames after VAR_GO=1 during which the received copies are overwritten (the display latches
/// at ~326 frames in the spike; the two copies appear from ~frame 21).
pub const SCAN_FRAMES: u64 = 340;

/// The grid tile of a 16.16/tiles coordinate: the game centers tile `n` at `n + 0.5`, so the tile
/// is its floor (`7.5 -> 7`).
#[must_use]
pub fn tile_floor(value: f64) -> i32 {
    value.floor() as i32
}

/// One live ghost object's drawn position, from the field object's fixed world coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct GhostInFront {
    pub friend: String,
    pub uid: u16,
    pub sprite: u16,
    pub x: f64,
    pub y: f64,
}

/// The friend's ghost standing in the tile the player faces when A is pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerTarget {
    pub friend: String,
    pub uid: u16,
    pub sprite: u16,
    pub tile: (u16, u16),
}

/// The tile the player faces: one step in the facing direction (0 up, 1 down, 2 left, 3 right).
#[must_use]
pub fn facing_tile(player: &LocalPlayer) -> (i32, i32) {
    let (x, y) = (tile_floor(player.x), tile_floor(player.y));
    match player.facing {
        0 => (x, y - 1),
        1 => (x, y + 1),
        2 => (x - 1, y),
        _ => (x + 1, y),
    }
}

/// The ghost drawn in the player's facing tile, or `None` when there is not exactly one.
#[must_use]
pub fn find_trigger_target(player: &LocalPlayer, ghosts: &[GhostInFront]) -> Option<TriggerTarget> {
    let facing = facing_tile(player);
    let mut matches = ghosts
        .iter()
        .filter(|ghost| {
            tile_floor(ghost.x) == facing.0 && tile_floor(ghost.y) == facing.1
        });
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(TriggerTarget {
        friend: first.friend.clone(),
        uid: first.uid,
        sprite: first.sprite,
        tile: (u16::try_from(facing.0).ok()?, u16::try_from(facing.1).ok()?),
    })
}

/// What the trigger told the trade bridge this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerEvent {
    Poked { friend: String },
    /// The ghost was restored and the game did not start the trade script.
    Missed,
}

/// One RAM action of the trigger state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerAction {
    Poke { uid: u16, sprite: u16, tile: (u16, u16) },
    Restore { uid: u16, sprite: u16 },
}

/// What one frame before the emulator runs asks the shared world to do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TriggerStep {
    pub actions: Vec<TriggerAction>,
    /// Set when this frame poked a friend's ghost (the bridge arms for that friend).
    pub started: Option<String>,
    /// Set when this frame restored the grid.
    pub restored: bool,
    /// Set when the grid was restored without the trade script running (the bridge disarms).
    pub missed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TriggerState {
    Idle,
    Poked { target: TriggerTarget, frame: u64 },
}

/// The pure trigger state machine: one-frame grid poke + script id, restore once ScriptWork is
/// active (or after [`TRIGGER_WAIT_FRAMES`] as a safety net).
pub struct GhostTrigger {
    state: TriggerState,
}

impl Default for GhostTrigger {
    fn default() -> Self {
        GhostTrigger::new()
    }
}

impl GhostTrigger {
    #[must_use]
    pub fn new() -> GhostTrigger {
        GhostTrigger {
            state: TriggerState::Idle,
        }
    }

    /// Whether a poke is waiting for ScriptWork / restore.
    #[must_use]
    pub fn pending(&self) -> bool {
        !matches!(self.state, TriggerState::Idle)
    }

    /// Decide this frame's trigger actions. `candidate` is the ghost in front when A is pressed.
    pub fn step(
        &mut self,
        frame: u64,
        a_pressed: bool,
        enabled: bool,
        script_active: bool,
        candidate: Option<TriggerTarget>,
    ) -> TriggerStep {
        match self.state.clone() {
            TriggerState::Idle => {
                if !enabled || script_active || !a_pressed {
                    return TriggerStep::default();
                }
                let Some(target) = candidate else {
                    return TriggerStep::default();
                };
                let actions = vec![TriggerAction::Poke {
                    uid: target.uid,
                    sprite: target.sprite,
                    tile: target.tile,
                }];
                let started = Some(target.friend.clone());
                self.state = TriggerState::Poked { target, frame };
                TriggerStep {
                    actions,
                    started,
                    restored: false,
                    missed: false,
                }
            }
            TriggerState::Poked { target, frame: poked } => {
                let restore = !enabled
                    || script_active
                    || frame.saturating_sub(poked) > TRIGGER_WAIT_FRAMES;
                if restore {
                    self.state = TriggerState::Idle;
                    TriggerStep {
                        actions: vec![TriggerAction::Restore {
                            uid: target.uid,
                            sprite: target.sprite,
                        }],
                        started: None,
                        restored: true,
                        missed: !script_active,
                    }
                } else {
                    TriggerStep::default()
                }
            }
        }
    }
}

/// The live ghost object offsets the trigger touches (grid x/y as `u32` and the script id).
const OBJECT_GRID_X: u32 = 0x40;
const OBJECT_GRID_Y: u32 = 0x44;
const OBJECT_SCRIPT_ID: u32 = 0x18;

/// Map trigger actions to exact ghost-object RAM writes (only `+0x40/+0x44` grid and `+0x18`
/// script id; never any other object).
#[must_use]
pub fn plan_trigger_writes(ram: &[u8], actions: &[TriggerAction]) -> Vec<RamWrite> {
    let mut out = Vec::new();
    for action in actions {
        match action {
            TriggerAction::Poke {
                uid,
                sprite,
                tile,
            } => {
                let Some(base) = super::ghost::find_ghost_object(ram, *uid, *sprite) else {
                    continue;
                };
                out.push(RamWrite {
                    addr: base + OBJECT_GRID_X,
                    bytes: u32::from(tile.0).to_le_bytes().to_vec(),
                });
                out.push(RamWrite {
                    addr: base + OBJECT_GRID_Y,
                    bytes: u32::from(tile.1).to_le_bytes().to_vec(),
                });
                out.push(RamWrite {
                    addr: base + OBJECT_SCRIPT_ID,
                    bytes: TRADE_SCRIPT_ID.to_le_bytes().to_vec(),
                });
            }
            TriggerAction::Restore { uid, sprite } => {
                let Some(base) = super::ghost::find_ghost_object(ram, *uid, *sprite) else {
                    continue;
                };
                out.push(RamWrite {
                    addr: base + OBJECT_GRID_X,
                    bytes: u32::from(SENTINEL_GRID.0).to_le_bytes().to_vec(),
                });
                out.push(RamWrite {
                    addr: base + OBJECT_GRID_Y,
                    bytes: u32::from(SENTINEL_GRID.1).to_le_bytes().to_vec(),
                });
                out.push(RamWrite {
                    addr: base + OBJECT_SCRIPT_ID,
                    bytes: GHOST_SCRIPT_ID.to_le_bytes().to_vec(),
                });
            }
        }
    }
    out
}

/// The active link script's variables read from RAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptSnapshot {
    pub base: u32,
    pub picked: u16,
    pub slot: u16,
    pub go: u16,
    /// The link menu choice: `CHOICE_TRADE`, `CHOICE_BATTLE`, `0` while the menu is open or
    /// `0xFFFE` after B cancelled.
    pub choice: u16,
}

/// Read the active link ScriptWork and its variables; `None` when the link script is not
/// standing in RAM.
#[must_use]
pub fn read_script(ram: &[u8]) -> Option<ScriptSnapshot> {
    let base = link_contract::find_trade_script_work(ram)?;
    Some(ScriptSnapshot {
        base,
        picked: link_contract::read_var(ram, base, VAR_PICKED)?,
        slot: link_contract::read_var(ram, base, VAR_SLOT)?,
        go: link_contract::read_var(ram, base, VAR_GO)?,
        choice: link_contract::read_var(ram, base, VAR_CHOICE)?,
    })
}

/// One live trade from the step-1 engine, as the bridge needs to see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameTradeObs {
    pub id: String,
    pub partner: String,
    pub role: Role,
    pub phase: Phase,
    pub via: Option<String>,
    /// The durable journal record reached `committed` (or beyond).
    pub committed: bool,
    /// A journal record exists (prepared/committed/written/saved).
    pub prepared: bool,
}

/// The engine's trades as the bridge sees them. `committed` is true only for a commit the runtime
/// made durable and the engine acknowledged in this session (`durable`): a journal line that is
/// readable but whose `sync_all` failed must never start the game's trade.
pub fn observe_trades(
    views: Vec<crate::trade::protocol::TradeView>,
    journal_phase: impl Fn(&str) -> Option<JournalPhase>,
    durable: &std::collections::HashSet<String>,
) -> Vec<GameTradeObs> {
    views
        .into_iter()
        .map(|view| {
            let phase = journal_phase(&view.id);
            GameTradeObs {
                committed: durable.contains(&view.id),
                prepared: matches!(
                    phase,
                    Some(
                        JournalPhase::Prepared
                            | JournalPhase::Committed
                            | JournalPhase::Written
                            | JournalPhase::Saved
                    )
                ),
                id: view.id,
                partner: view.partner,
                role: view.role,
                phase: view.phase,
                via: view.via,
            }
        })
        .collect()
}

/// One frame of observations for the bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameObservation {
    pub script: Option<ScriptSnapshot>,
    pub friend_present: bool,
    pub trades: Vec<GameTradeObs>,
}

/// What the bridge asks the runtime to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameEffect {
    /// Write VAR_GO (`1` trade, `2` cancel/end) into the trade ScriptWork.
    SetGo(u16),
    /// Offer our picked slot to the friend (id chosen by the runtime).
    Offer { id: String, to: String, slot: u8 },
    /// Answer the friend's open in-game offer with our picked slot.
    Answer { id: String, slot: u8 },
    /// The proposer confirms automatically once the partner answered.
    Confirm { id: String },
    /// The bridge left this trade before the game traded: if it still commits, step 1's executor
    /// writes it like a Binder trade.
    Release { id: String },
    /// Cancel the trade before prepare (step 1's cancel rules still apply).
    Cancel { id: String },
    /// VAR_GO=1 was written: start overwriting the received copies with the committed bytes.
    /// `friend` is the partner whose display name the game's trade animation names.
    BeginInject { id: String, slot: u8, friend: String },
    /// The script ended: verify the party slot (or fall back to the executor raw write).
    Verify { id: String, slot: u8 },
    /// The link menu chose Combatir: stop trading and let the battle bridge take the waiting
    /// script (odd task L31 (1)).
    Battle { friend: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BridgeState {
    Idle,
    Armed { friend: String, since: u64 },
    /// The party screen is open. `open` holds the friend's in-game trades seen non-terminal
    /// during this selection: only those ending now cancel it (earlier trades never do).
    Selecting { friend: String, open: Vec<String> },
    Negotiating {
        friend: String,
        slot: u8,
        trade_id: Option<String>,
        since: u64,
        confirm_sent: bool,
        last_phase: Option<Phase>,
    },
    Trading {
        friend: String,
        slot: u8,
        trade_id: String,
    },
}

/// The pure script-variable / protocol bridge for one in-game trade.
pub struct GameBridge {
    state: BridgeState,
}

impl Default for GameBridge {
    fn default() -> Self {
        GameBridge::new()
    }
}

impl GameBridge {
    #[must_use]
    pub fn new() -> GameBridge {
        GameBridge {
            state: BridgeState::Idle,
        }
    }

    /// The runtime poked a friend's ghost: wait for the trade script to stand in RAM.
    pub fn arm(&mut self, friend: String, frame: u64) {
        if matches!(self.state, BridgeState::Idle) {
            self.state = BridgeState::Armed {
                friend,
                since: frame,
            };
        }
    }

    /// The runtime restored the grid before the script appeared: stop arming.
    pub fn disarm(&mut self) {
        if matches!(self.state, BridgeState::Armed { .. }) {
            self.state = BridgeState::Idle;
        }
    }

    /// Whether the bridge is driving a trade (any non-idle state).
    #[must_use]
    pub fn busy(&self) -> bool {
        !matches!(self.state, BridgeState::Idle)
    }

    /// The friend the bridge is currently driving, when any.
    #[must_use]
    pub fn pending_friend(&self) -> Option<&str> {
        match &self.state {
            BridgeState::Armed { friend, .. }
            | BridgeState::Selecting { friend, .. }
            | BridgeState::Negotiating { friend, .. }
            | BridgeState::Trading { friend, .. } => Some(friend.as_str()),
            BridgeState::Idle => None,
        }
    }

    /// Abort the in-game flow because a command was refused (offer/answer failed): end the script
    /// and cancel the trade when it was started before prepare.
    pub fn abort(&mut self, _frame: u64) -> Vec<GameEffect> {
        let mut effects = Vec::new();
        if let BridgeState::Negotiating { trade_id, .. } = &self.state
            && let Some(id) = trade_id
        {
            effects.push(GameEffect::Cancel { id: id.clone() });
        }
        if !matches!(self.state, BridgeState::Idle) {
            effects.push(GameEffect::SetGo(VAR_GO_CANCEL));
        }
        if let BridgeState::Negotiating { trade_id: Some(id), .. } = &self.state {
            effects.push(GameEffect::Release { id: id.clone() });
        }
        self.state = BridgeState::Idle;
        effects
    }

    /// Observe one frame and return the effects to perform. `new_trade_id` is used only when the
    /// bridge sends its own offer.
    pub fn observe(
        &mut self,
        frame: u64,
        obs: &GameObservation,
        new_trade_id: &str,
    ) -> Vec<GameEffect> {
        match self.state.clone() {
            BridgeState::Idle => Vec::new(),
            BridgeState::Armed { friend, since } => {
                if let Some(script) = obs.script {
                    if script.choice == CHOICE_BATTLE {
                        self.state = BridgeState::Idle;
                        return vec![GameEffect::Battle { friend }];
                    }
                    if script.choice == 0xFFFE {
                        self.state = BridgeState::Idle;
                        return Vec::new();
                    }
                    let open = obs
                        .trades
                        .iter()
                        .filter(|trade| {
                            trade.partner == friend
                                && trade.via.as_deref() == Some("game")
                                && trade.role == Role::Partner
                                && trade.phase == Phase::Offered
                        })
                        .map(|trade| trade.id.clone())
                        .collect();
                    self.state = BridgeState::Selecting { friend, open };
                } else if frame.saturating_sub(since) > ARM_WAIT_FRAMES {
                    self.state = BridgeState::Idle;
                }
                Vec::new()
            }
            BridgeState::Selecting { friend, mut open } => {
                let Some(script) = obs.script else {
                    // The party screen was cancelled (script ended before picking): no trade.
                    self.state = BridgeState::Idle;
                    return Vec::new();
                };
                if script.choice == CHOICE_BATTLE {
                    self.state = BridgeState::Idle;
                    return vec![GameEffect::Battle { friend }];
                }
                if script.choice == 0xFFFE {
                    // B cancelled the link menu: the script halts on its own.
                    self.state = BridgeState::Idle;
                    return Vec::new();
                }
                if script.choice != CHOICE_TRADE && script.choice != 0 {
                    // The menu has not chosen the trade entry yet: keep waiting.
                    self.state = BridgeState::Selecting { friend, open };
                    return Vec::new();
                }
                if script.choice == 0 && script.picked != 0 {
                    // A picked value without the trade choice is not our flow.
                    self.state = BridgeState::Selecting { friend, open };
                    return Vec::new();
                }
                if !obs.friend_present {
                    self.state = BridgeState::Idle;
                    return vec![GameEffect::SetGo(VAR_GO_CANCEL)];
                }
                // The friend's in-game offer this selection could answer was cancelled (`open`
                // holds only those). Our own older offers and ended trades are history.
                let terminal = |phase: Phase| {
                    matches!(phase, Phase::Declined | Phase::Cancelled | Phase::Failed)
                };
                let cancelled = obs.trades.iter().any(|trade| {
                    trade.partner == friend
                        && trade.via.as_deref() == Some("game")
                        && terminal(trade.phase)
                        && open.contains(&trade.id)
                });
                if cancelled {
                    self.state = BridgeState::Idle;
                    return vec![GameEffect::SetGo(VAR_GO_CANCEL)];
                }
                for trade in &obs.trades {
                    if trade.partner == friend
                        && trade.via.as_deref() == Some("game")
                        && trade.role == Role::Partner
                        && trade.phase == Phase::Offered
                        && !open.contains(&trade.id)
                    {
                        open.push(trade.id.clone());
                    }
                }
                if script.picked == 0 {
                    self.state = BridgeState::Selecting { friend, open };
                    return Vec::new();
                }
                if script.picked != 1 {
                    self.state = BridgeState::Idle;
                    return vec![GameEffect::SetGo(VAR_GO_CANCEL)];
                }
                let Ok(slot) = u8::try_from(script.slot) else {
                    self.state = BridgeState::Idle;
                    return vec![GameEffect::SetGo(VAR_GO_CANCEL)];
                };
                if usize::from(slot) >= crate::trade::protocol::SLOT_COUNT {
                    self.state = BridgeState::Idle;
                    return vec![GameEffect::SetGo(VAR_GO_CANCEL)];
                }
                let incoming = obs.trades.iter().find(|trade| {
                    trade.partner == friend
                        && trade.role == Role::Partner
                        && trade.phase == Phase::Offered
                        && trade.via.as_deref() == Some("game")
                });
                if let Some(trade) = incoming {
                    let id = trade.id.clone();
                    self.state = BridgeState::Negotiating {
                        friend,
                        slot,
                        trade_id: Some(id.clone()),
                        since: frame,
                        confirm_sent: false,
                        last_phase: Some(Phase::Offered),
                    };
                    vec![GameEffect::Answer { id, slot }]
                } else {
                    let id = new_trade_id.to_string();
                    self.state = BridgeState::Negotiating {
                        friend: friend.clone(),
                        slot,
                        trade_id: Some(id.clone()),
                        since: frame,
                        confirm_sent: false,
                        last_phase: None,
                    };
                    vec![GameEffect::Offer {
                        id,
                        to: friend,
                        slot,
                    }]
                }
            }
            BridgeState::Negotiating {
                friend,
                slot,
                trade_id,
                since,
                mut confirm_sent,
                mut last_phase,
            } => {
                // Only this selection's own trade counts: an earlier trade with the same friend
                // (even a committed one) must never stand in for an offer not listed yet.
                let found = trade_id
                    .as_ref()
                    .and_then(|id| obs.trades.iter().find(|trade| &trade.id == id));
                if obs.script.is_none() {
                    let mut effects = Vec::new();
                    if let Some(trade) = found
                        && matches!(trade.phase, Phase::Offered | Phase::Answered)
                        && !trade.prepared
                    {
                        effects.push(GameEffect::Cancel {
                            id: trade.id.clone(),
                        });
                    }
                    effects.extend(trade_id.map(|id| GameEffect::Release { id }));
                    self.state = BridgeState::Idle;
                    return effects;
                }
                let Some(trade) = found else {
                    if !obs.friend_present
                        || frame.saturating_sub(since) >= WAIT_TIMEOUT_FRAMES
                    {
                        self.state = BridgeState::Idle;
                        let mut effects = vec![GameEffect::SetGo(VAR_GO_CANCEL)];
                        effects.extend(trade_id.map(|id| GameEffect::Release { id }));
                        return effects;
                    }
                    self.state = BridgeState::Negotiating {
                        friend,
                        slot,
                        trade_id,
                        since,
                        confirm_sent,
                        last_phase,
                    };
                    return Vec::new();
                };
                let id = trade.id.clone();
                let pre_prepare = matches!(trade.phase, Phase::Offered | Phase::Answered)
                    && !trade.prepared;
                if matches!(
                    trade.phase,
                    Phase::Declined | Phase::Cancelled | Phase::Failed
                ) {
                    self.state = BridgeState::Idle;
                    return vec![GameEffect::SetGo(VAR_GO_CANCEL), GameEffect::Release { id }];
                }
                if trade.committed {
                    let begin = GameEffect::BeginInject {
                        id: id.clone(),
                        slot,
                        friend: friend.clone(),
                    };
                    self.state = BridgeState::Trading {
                        friend,
                        slot,
                        trade_id: id,
                    };
                    return vec![GameEffect::SetGo(VAR_GO_TRADE), begin];
                }
                if !obs.friend_present || frame.saturating_sub(since) >= WAIT_TIMEOUT_FRAMES {
                    let mut effects = vec![GameEffect::SetGo(VAR_GO_CANCEL)];
                    if pre_prepare {
                        effects.push(GameEffect::Cancel { id: id.clone() });
                    }
                    effects.push(GameEffect::Release { id });
                    self.state = BridgeState::Idle;
                    return effects;
                }
                if last_phase != Some(trade.phase) {
                    last_phase = Some(trade.phase);
                    let confirm = !confirm_sent
                        && trade.role == Role::Proposer
                        && trade.phase == Phase::Answered;
                    if confirm {
                        confirm_sent = true;
                    }
                    self.state = BridgeState::Negotiating {
                        friend,
                        slot,
                        trade_id: Some(id.clone()),
                        since: frame,
                        confirm_sent,
                        last_phase,
                    };
                    if confirm {
                        return vec![GameEffect::Confirm { id }];
                    }
                    return Vec::new();
                }
                self.state = BridgeState::Negotiating {
                    friend,
                    slot,
                    trade_id: Some(id),
                    since,
                    confirm_sent,
                    last_phase,
                };
                Vec::new()
            }
            BridgeState::Trading {
                friend: _,
                slot,
                trade_id,
            } => {
                if let Some(script) = obs.script {
                    if script.go != VAR_GO_TRADE {
                        vec![GameEffect::SetGo(VAR_GO_TRADE)]
                    } else {
                        Vec::new()
                    }
                } else {
                    self.state = BridgeState::Idle;
                    vec![GameEffect::Verify {
                        id: trade_id,
                        slot,
                    }]
                }
            }
        }
    }
}

const BLOCK_POSITION: [[usize; 4]; 24] = [
    [0, 1, 2, 3],
    [0, 1, 3, 2],
    [0, 2, 1, 3],
    [0, 3, 1, 2],
    [0, 2, 3, 1],
    [0, 3, 2, 1],
    [1, 0, 2, 3],
    [1, 0, 3, 2],
    [2, 0, 1, 3],
    [3, 0, 1, 2],
    [2, 0, 3, 1],
    [3, 0, 2, 1],
    [1, 2, 0, 3],
    [1, 3, 0, 2],
    [2, 1, 0, 3],
    [3, 1, 0, 2],
    [2, 3, 0, 1],
    [3, 2, 0, 1],
    [1, 2, 3, 0],
    [1, 3, 2, 0],
    [2, 1, 3, 0],
    [3, 1, 2, 0],
    [2, 3, 1, 0],
    [3, 2, 1, 0],
];

const CRYPT_MULT: u32 = 0x41c6_4e6d;
const CRYPT_ADD: u32 = 0x6073;
const BLOCKS_START: usize = 8;
const BLOCK_SIZE: usize = 32;
/// The primary and shadow party ranges (offsets from the save-block pointer): never overwritten.
const PARTY_PRIMARY_OFFSET: u32 = 0x197F8;
const PARTY_SHADOW_OFFSET: u32 = 0x5FC1C;
const PTY_PTR_ADDR: u32 = 0x0200_0024;

fn crypt_stream_tables() -> ([u32; 64], [u32; 64]) {
    let mut a = [0u32; 64];
    let mut b = [0u32; 64];
    let (mut ma, mut mb) = (CRYPT_MULT, CRYPT_ADD);
    for i in 0..64 {
        a[i] = ma;
        b[i] = mb;
        ma = ma.wrapping_mul(CRYPT_MULT);
        mb = mb.wrapping_mul(CRYPT_MULT).wrapping_add(CRYPT_ADD);
    }
    (a, b)
}

fn crypt_key(a: &[u32; 64], b: &[u32; 64], word: usize, seed: u16) -> u16 {
    let value = u32::from(seed)
        .wrapping_mul(a[word])
        .wrapping_add(b[word]);
    (value >> 16) as u16
}

fn u16_ram(ram: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([ram[at], ram[at + 1]])
}

fn u32_ram(ram: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([ram[at], ram[at + 1], ram[at + 2], ram[at + 3]])
}

/// A `PlayerInfo.name[8]` field holds at most 7 UTF-16 code units plus a `0xFFFF` terminator
/// (the game's `wcharsncpy(..., 8)`).
pub const PARTNER_NAME_UNITS: usize = 7;

/// Frames after VAR_GO=1 before the friend's name is written into the trade trainer: after the
/// game's `InitSide` branch (frames 49-60 in the spike) and before `ShowMessage` copies the
/// partner into the wordSet (frames ~960-1020).
pub const TRAINER_NAME_WRITE_FRAMES: u64 = 120;

/// Encode `name` into the game's 8-unit UTF-16 trainer name field: at most 7 code units
/// (never splitting a surrogate pair), U+FFFF/U+FFFE/U+F000 stripped, at least one unit left,
/// then a `0xFFFF` terminator and `0xFFFF` padding. `None` when nothing usable remains.
#[must_use]
pub fn encode_partner_name(name: &str) -> Option<[u16; 8]> {
    let mut field = [0xffffu16; 8];
    let mut len = 0usize;
    for c in name.chars() {
        let mut buf = [0u16; 2];
        let encoded = c.encode_utf16(&mut buf);
        if encoded
            .iter()
            .any(|&unit| matches!(unit, 0xffff | 0xfffe | 0xf000))
        {
            continue;
        }
        if len + encoded.len() > PARTNER_NAME_UNITS {
            break;
        }
        field[len..len + encoded.len()].copy_from_slice(encoded);
        len += encoded.len();
    }
    if len == 0 {
        return None;
    }
    // The remaining slots stay `0xFFFF`: the terminator at `len` and the padding after it.
    Some(field)
}

/// The primary and shadow party byte ranges in main RAM, from the party block pointer.
fn party_ranges(ram: &[u8]) -> Vec<(u32, u32)> {
    let mut ranges = Vec::new();
    let ptr_at = (PTY_PTR_ADDR - DS_RAM_START) as usize;
    if ptr_at + 4 > ram.len() {
        return ranges;
    }
    let ptr = u32_ram(ram, ptr_at);
    if (DS_RAM_START..DS_RAM_END).contains(&ptr) {
        for offset in [PARTY_PRIMARY_OFFSET, PARTY_SHADOW_OFFSET] {
            if let Some(start) = ptr.checked_add(offset)
                && let Some(end) = start.checked_add(ram::PARTY_SLOT_LEN as u32 * 6)
            {
                ranges.push((start, end));
            }
        }
    }
    ranges
}

/// Bytes of the `PlayerInfo.name[8]` field.
const PLAYER_INFO_NAME_BYTES: u32 = 16;
/// Offsets in the trade trainer's `PlayerInfo` (spike section 1: after the name field).
const PLAYER_INFO_ID_OFFSET: usize = 0x10;
const PLAYER_INFO_PROFILE_ID_OFFSET: usize = 0x14;
const PLAYER_INFO_REGION_OFFSET: usize = 0x1A;
const PLAYER_INFO_GENDER_OFFSET: usize = 0x1D;
/// The bytes of a `PlayerInfo` the signature reads (up to and including `gender`).
const PLAYER_INFO_SIGNATURE_SPAN: usize = PLAYER_INFO_GENDER_OFFSET + 1;
/// `region` (a u8, followed by the u8 `version`) the game's `PlayerInfo_Init` writes (spike
/// section 1: `region = 2`).
const PLAYER_INFO_REGION: u8 = 2;
/// `gender` the reused trade record 24 sets from its `trainer_gender` (word 20 = 1).
const TRADE_TRAINER_GENDER: u8 = 1;

/// Whether the 8-unit name field at `at` holds `pattern` (name units + `0xFFFF` terminator;
/// the padding after the terminator is the game's own) and is followed by the trade trainer's
/// `PlayerInfo` signature.
fn signed_trainer_name_at(ram: &[u8], at: usize, pattern: &[u16; 8], len: usize) -> bool {
    if at + PLAYER_INFO_SIGNATURE_SPAN > ram.len() {
        return false;
    }
    for (i, &unit) in pattern[..=len].iter().enumerate() {
        if u16_ram(ram, at + i * 2) != unit {
            return false;
        }
    }
    u32_ram(ram, at + PLAYER_INFO_ID_OFFSET) == 0
        && u32_ram(ram, at + PLAYER_INFO_PROFILE_ID_OFFSET) == 0
        && ram[at + PLAYER_INFO_REGION_OFFSET] == PLAYER_INFO_REGION
        && ram[at + PLAYER_INFO_GENDER_OFFSET] == TRADE_TRAINER_GENDER
}

/// Plan the 16-byte write of the friend's name into the trade trainer's `PlayerInfo.name[8]`:
/// scan main RAM for `expected` as an 8-unit name field (chars + `0xFFFF` terminator) whose
/// following `PlayerInfo` signature matches (`id` and `profileId` 0, `region` 2, `gender` 1,
/// the offer record's trainer gender), outside the party ranges. Exactly one match is required;
/// zero or several keep the ROM name, as does an unencodable friend name.
#[must_use]
pub fn plan_trainer_name_write(ram: &[u8], expected: &str, friend: &str) -> Option<RamWrite> {
    let encoded = encode_partner_name(friend)?;
    let expected = encode_partner_name(expected)?;
    let len = expected.iter().position(|&unit| unit == 0xffff)?;
    let ranges = party_ranges(ram);
    let mut found: Option<usize> = None;
    let mut at = 0usize;
    while at + PLAYER_INFO_SIGNATURE_SPAN <= ram.len() {
        if u16_ram(ram, at) == expected[0]
            && signed_trainer_name_at(ram, at, &expected, len)
        {
            let addr = DS_RAM_START + at as u32;
            let end = addr.checked_add(PLAYER_INFO_NAME_BYTES)?;
            let in_party = ranges
                .iter()
                .any(|&(start, stop)| addr < stop && end > start);
            if !in_party {
                if found.is_some() {
                    return None; // ambiguous: keep the ROM name
                }
                found = Some(at);
            }
        }
        at += 2;
    }
    let at = found?;
    Some(RamWrite {
        addr: DS_RAM_START + at as u32,
        bytes: encoded.into_iter().flat_map(u16::to_le_bytes).collect(),
    })
}

/// Every 8-unit name field holding `expected` in main RAM, described with the `PlayerInfo`
/// fields the signature reads (for the log line when the override keeps the ROM name).
#[must_use]
pub fn trainer_name_candidates(ram: &[u8], expected: &str) -> Vec<String> {
    let Some(pattern) = encode_partner_name(expected) else {
        return Vec::new();
    };
    let Some(len) = pattern.iter().position(|&unit| unit == 0xffff) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + PLAYER_INFO_SIGNATURE_SPAN <= ram.len() {
        if (0..=len).all(|i| u16_ram(ram, at + i * 2) == pattern[i]) {
            out.push(format!(
                "0x{:08X} id={} profile={} region={} gender={}",
                DS_RAM_START + at as u32,
                u32_ram(ram, at + PLAYER_INFO_ID_OFFSET),
                u32_ram(ram, at + PLAYER_INFO_PROFILE_ID_OFFSET),
                ram[at + PLAYER_INFO_REGION_OFFSET],
                ram[at + PLAYER_INFO_GENDER_OFFSET],
            ));
        }
        at += 2;
    }
    out
}

/// One-shot step of the trade trainer name override.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TradeTrainerName {
    finished: bool,
}

/// What the trade trainer name override does this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrainerNameStep {
    /// Not in the write window yet, or already handled.
    Wait,
    /// Write this 16-byte name field once.
    Write(RamWrite),
    /// The scan window closed without exactly one match: keep the ROM name.
    KeepOriginal,
}

impl TradeTrainerName {
    /// Advance one frame: from `started + TRAINER_NAME_WRITE_FRAMES` through
    /// `started + SCAN_FRAMES` plan the write; the first unique match finishes it, and a window
    /// that closes unmatched reports `KeepOriginal` once.
    pub fn step(
        &mut self,
        frame: u64,
        started: u64,
        ram: &[u8],
        expected: &str,
        friend: &str,
    ) -> TrainerNameStep {
        if self.finished {
            return TrainerNameStep::Wait;
        }
        let elapsed = frame.saturating_sub(started);
        if elapsed > SCAN_FRAMES {
            self.finished = true;
            return TrainerNameStep::KeepOriginal;
        }
        if elapsed < TRAINER_NAME_WRITE_FRAMES {
            return TrainerNameStep::Wait;
        }
        match plan_trainer_name_write(ram, expected, friend) {
            Some(write) => {
                self.finished = true;
                TrainerNameStep::Write(write)
            }
            None => TrainerNameStep::Wait,
        }
    }
}

/// The received-Pokémon scan: every 220-byte window in main RAM that decrypts with a valid
/// checksum to `offer.species` and `offer.trainer_id` (low 16 bits of the OT id) outside the
/// primary and shadow party ranges becomes a write of `received` over it.
#[must_use]
pub fn plan_received_writes(
    ram: &[u8],
    offer: OfferRecord,
    received: &[u8; 220],
) -> Vec<RamWrite> {
    let mut out = Vec::new();
    if ram.len() < 220 {
        return out;
    }
    let (a, b) = crypt_stream_tables();
    let ranges = party_ranges(ram);
    let mut at = 0usize;
    while at + 220 <= ram.len() {
        let addr = DS_RAM_START + at as u32;
        let end = addr + 220;
        if ranges.iter().any(|&(start, stop)| addr < stop && end > start) {
            at += 2;
            continue;
        }
        if offer_copy_at(ram, at, offer, &a, &b) {
            out.push(RamWrite {
                addr,
                bytes: received.to_vec(),
            });
        }
        at += 2;
    }
    out
}

/// Whether the 220 bytes at `at` decrypt, with a valid checksum, to the offer record's species and
/// OT TID (the game's own received Pokémon).
fn offer_copy_at(ram: &[u8], at: usize, offer: OfferRecord, a: &[u32; 64], b: &[u32; 64]) -> bool {
    if at + 220 > ram.len() {
        return false;
    }
    let pid = u32_ram(ram, at);
    let chk = u16_ram(ram, at + 6);
    if pid == 0 && chk == 0 {
        return false;
    }
    let idx = (((pid >> 13) & 31) % 24) as usize;
    let phys = BLOCK_POSITION[idx][0];
    let block_at = BLOCKS_START + phys * BLOCK_SIZE;
    if u16_ram(ram, at + block_at) ^ crypt_key(a, b, phys * 16, chk) != offer.species {
        return false;
    }
    if u16_ram(ram, at + block_at + 4) ^ crypt_key(a, b, phys * 16 + 2, chk) != offer.trainer_id {
        return false;
    }
    // Verify the full checksum before accepting (cheap: only after the species/TID hit).
    let mut sum = 0u16;
    for word in 0..64 {
        let cipher = u16_ram(ram, at + BLOCKS_START + word * 2);
        sum = sum.wrapping_add(cipher ^ crypt_key(a, b, word, chk));
    }
    sum == chk
}

/// The game's own received copies the scan saw during one trade animation: the offer record and
/// the PIDs of the copies it overwrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameCopies {
    pub offer: OfferRecord,
    pub pids: Vec<u32>,
    /// PIDs in the party when the game's trade started (VAR_GO=1).
    pub party_before: Vec<u32>,
}

/// Whether one party slot holds the game's own trade record for `offer`.
#[must_use]
pub fn is_offer_copy(slot: &[u8; 220], offer: OfferRecord) -> bool {
    let (a, b) = crypt_stream_tables();
    offer_copy_at(slot, 0, offer, &a, &b)
}

/// Emulated frames the chosen party slot must stay unchanged after the trade script ends before
/// it is judged (~2 s at 60 fps). The game keeps updating the party for a moment after its
/// script has ended (e2e rerun at abd17da): judging earlier sees an intermediate state, and a
/// fallback write could be overwritten by the game's own update. Counted in emulated frames, not
/// wall time: a paused emulator ticks the same frame again and must not settle the slot.
pub const SLOT_SETTLE_FRAMES: u64 = 120;

/// Waits for the chosen party slot to settle once the trade script has ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlotSettle {
    last: Option<[u8; 220]>,
    since: u64,
}

impl SlotSettle {
    /// Feed this frame's slot (`None` when the party is unreadable). True once the slot holds the
    /// received bytes, or has held the same bytes for [`SLOT_SETTLE_FRAMES`] emulated frames.
    pub fn settled(
        &mut self,
        slot: Option<&[u8; 220]>,
        received: &[u8; 220],
        frame: u64,
    ) -> bool {
        let Some(slot) = slot else {
            self.last = None;
            return false;
        };
        if slot == received {
            return true;
        }
        if self.last.as_ref() != Some(slot) {
            self.last = Some(*slot);
            self.since = frame;
            return false;
        }
        frame.saturating_sub(self.since) >= SLOT_SETTLE_FRAMES
    }
}

/// The raw bytes of party slot `slot`, or `None` when the party is unreadable or shorter.
#[must_use]
pub fn party_slot(ram: &[u8], layout: PartyLayout, slot: u8) -> Option<[u8; 220]> {
    let view = RamView::new(ram, RamSource::MemoryMap);
    let dump = ram::read_party(&view, layout).ok()?;
    let index = usize::from(slot);
    if u32::try_from(index).ok()? >= dump.count {
        return None;
    }
    dump.slots.get(index).copied()
}

/// Holds back received-copy writes until the copy is finished: the game builds its 220-byte
/// copy over several frames and the checksum covers only bytes 0x08..0x87, so a copy that
/// already matches may still get its tail written. Overwriting it then leaves a hybrid record
/// (link-spike.md, spike 5). A match is written only when it held the same 220 bytes on an
/// earlier emulated frame too; a repeated frame (the emulator paused ticks one frame again) is
/// ignored.
#[derive(Debug, Clone, Default)]
pub struct StableCopies {
    frame: Option<u64>,
    last: Vec<(u32, [u8; 220])>,
}

impl StableCopies {
    /// Keep the planned writes whose target held the same bytes on the previous emulated frame.
    /// Two samples of the same frame are not a stable copy and never write.
    pub fn filter(&mut self, frame: u64, ram: &[u8], writes: Vec<RamWrite>) -> Vec<RamWrite> {
        if self.frame == Some(frame) {
            return Vec::new();
        }
        self.frame = Some(frame);
        let mut seen = Vec::with_capacity(writes.len());
        let mut out = Vec::new();
        for write in writes {
            let Some(at) = write.addr.checked_sub(DS_RAM_START).map(|at| at as usize) else {
                continue;
            };
            let Some(current) = ram.get(at..at + 220).and_then(|b| <[u8; 220]>::try_from(b).ok())
            else {
                continue;
            };
            let addr = write.addr;
            if self.last.iter().any(|(was, bytes)| *was == addr && *bytes == current) {
                out.push(write);
            }
            seen.push((addr, current));
        }
        self.last = seen;
        out
    }
}

/// What to do with a committed in-game trade once the trade script has ended.
#[derive(Debug, Clone, PartialEq)]
pub enum AfterScript {
    /// The journal record is already `written` or `saved`; nothing to do.
    AlreadyWritten,
    /// The party slot already holds the received bytes: mark the journal `written`.
    MarkWritten { addr: u32, slot: u8 },
    /// The game did not leave the received bytes in the slot: fall back to the executor raw write
    /// of that slot (same gate and checks).
    Fallback(WritePlan),
    /// Not safe to write yet (battle/menu/party unreadable); retry later.
    Wait(String),
    /// A received Pokémon with the same PID is already in another slot.
    Blocked(String),
    /// The committed record cannot be applied (invalid bytes/entry/slot); fail the trade.
    Refuse(String),
}

/// Decide whether the game left the received bytes in the party slot, or whether step 1's executor
/// must write the slot itself (same safe-state gate and journal checks).
#[allow(clippy::too_many_arguments)]
pub fn decide_after_script(
    ram: &[u8],
    layout: PartyLayout,
    game_code: &[u8],
    battle: Option<&ryu_core::battle::BattleFlag>,
    zones: Option<&dyn ZoneTable>,
    entry: &Entry,
    tables: Option<&serde_json::Value>,
    copies: Option<&GameCopies>,
) -> AfterScript {
    if matches!(entry.phase, JournalPhase::Written | JournalPhase::Saved) {
        return AfterScript::AlreadyWritten;
    }
    if entry.phase != JournalPhase::Committed {
        return AfterScript::Refuse(format!(
            "the journal record for {} is not committed",
            entry.id
        ));
    }
    let received = match crate::trade::slot_from_hex(&entry.received_bytes) {
        Ok(bytes) => bytes,
        Err(err) => {
            return AfterScript::Refuse(format!("the received bytes are not a party slot: {err}"));
        }
    };
    if let Err(err) =
        crate::trade::validate::validate_received(&received, entry.received_pid, tables)
    {
        return AfterScript::Refuse(format!("the received Pokémon is not usable: {err}"));
    }
    let view = RamView::new(ram, RamSource::MemoryMap);
    let dump = match ram::read_party(&view, layout) {
        Ok(dump) => dump,
        Err(err) => {
            return AfterScript::Wait(format!(
                "the party is not readable: {}",
                ram::describe_error(err)
            ));
        }
    };
    if !(1..=6).contains(&dump.count) {
        return AfterScript::Wait(format!("the party count {} is not usable", dump.count));
    }
    let slot = usize::from(entry.slot);
    if slot >= ram::PARTY_SLOT_COUNT || u32::try_from(slot).is_ok_and(|s| s >= dump.count) {
        return AfterScript::Refuse(format!(
            "your offered Pokémon is no longer in slot {}",
            entry.slot
        ));
    }
    let Some(addr) = dump
        .ptr
        .checked_add(layout.slots_offset)
        .and_then(|base| base.checked_add(u32::from(entry.slot) * ram::PARTY_SLOT_LEN as u32))
    else {
        return AfterScript::Refuse("the party slot address overflows".to_string());
    };
    if dump.slots[slot] == received {
        return AfterScript::MarkWritten {
            addr,
            slot: entry.slot,
        };
    }
    let active = usize::try_from(dump.count).unwrap_or(0).min(ram::PARTY_SLOT_COUNT);
    if (0..active).any(|i| {
        i != slot && crate::trade::executor::pid_of(&dump.slots[i]) == Some(entry.received_pid)
    }) {
        return AfterScript::Blocked(DUPLICATE_ERROR.to_string());
    }
    // The fallback replaces only what this trade left in the slot: the given Pokémon (the game did
    // not trade) or the game's own trade record of THIS animation (same offer and a PID the scan
    // saw, or with no copy seen a PID new to the party; an older trade of the same offer has
    // another PID). Anything else means the
    // party changed while waiting: never overwrite an unrelated Pokémon (step 1's executor rule).
    let occupant = &dump.slots[slot];
    let given = crate::trade::slot_from_hex(&entry.given_bytes).ok();
    let ours = given.as_ref() == Some(occupant)
        || copies.is_some_and(|copies| {
            is_offer_copy(occupant, copies.offer)
                && crate::trade::executor::pid_of(occupant).is_some_and(|pid| {
                    // A copy the scan saw; or, when it saw none, the record the game just
                    // created (a PID that was not in the party when the trade started).
                    copies.pids.contains(&pid)
                        || (copies.pids.is_empty() && !copies.party_before.contains(&pid))
                })
        });
    if !ours {
        return AfterScript::Blocked(format!(
            "the Pokémon in slot {} changed while the trade waited; it was not overwritten",
            entry.slot
        ));
    }
    if let Err(reason) =
        crate::trade::executor::safe_to_write(ram, layout, game_code, battle, zones)
    {
        return AfterScript::Wait(reason);
    }
    AfterScript::Fallback(WritePlan {
        addr,
        slot: entry.slot,
        bytes: received.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::ram::{BOUNDLESS, PARTY_PTR_ADDR, layout_for_game_code};
    use crate::trade::executor::{self, ZoneTable};
    use crate::trade::hex_encode;
    use crate::trade::identity::SaveIdentity;
    use crate::trade::test_support::slot_bytes;

    const GAME_CODE: &[u8] = b"IMWE";
    const PTR: u32 = 0x0220_0000;
    const BATTLE_AT: u32 = 0x0230_0000;
    const ZONE_COPY: u32 = 0x5232C;
    const OVERLAY80_AT: u32 = 0x021EA860;
    const OVERLAY80_SIG: [u8; 32] = [
        0x01, 0x60, 0x70, 0x47, 0x00, 0x4B, 0x18, 0x47, 0x61, 0xA8, 0x1E, 0x02, 0x70, 0xB5, 0x84,
        0xB0, 0x05, 0x1C, 0x29, 0x89, 0x1D, 0x48, 0x60, 0xF6, 0xDB, 0xF8, 0x04, 0x1C, 0xA8, 0x69,
        0x2C, 0xF6,
    ];
    const PARTY_OVERLAY_AT: u32 = 0x0219_9A00;
    const PARTY_OVERLAY_SIG: [u8; 32] = [
        0xF8, 0xB5, 0x0D, 0x1C, 0x06, 0x1C, 0x28, 0x68, 0x14, 0x1C, 0x00, 0x28, 0x02, 0xD0, 0x01,
        0x28, 0x14, 0xD0, 0x1A, 0xE0, 0x03, 0x22, 0x01, 0x20, 0x17, 0x21, 0x12, 0x04, 0x01, 0x27,
        0xA0, 0xF6,
    ];

    struct FakeZones(&'static [u16]);

    impl ZoneTable for FakeZones {
        fn names(&self, zone: u16) -> bool {
            self.0.contains(&zone)
        }
    }

    fn zones() -> FakeZones {
        FakeZones(&[443])
    }

    fn layout() -> PartyLayout {
        layout_for_game_code(GAME_CODE)
    }

    fn battle_flag() -> ryu_core::battle::BattleFlag {
        ryu_core::battle::BattleFlag {
            addr: BATTLE_AT,
            at: BATTLE_AT,
            bytes: vec![1, 2, 3, 4],
            overlay: 167,
            family: "b2w2".into(),
        }
    }

    fn off(addr: u32) -> usize {
        (addr - DS_RAM_START) as usize
    }

    fn put16(ram: &mut [u8], addr: u32, value: u16) {
        ram[off(addr)..off(addr) + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put32(ram: &mut [u8], addr: u32, value: u32) {
        ram[off(addr)..off(addr) + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_bytes(ram: &mut [u8], addr: u32, bytes: &[u8]) {
        ram[off(addr)..off(addr) + bytes.len()].copy_from_slice(bytes);
    }

    fn safe_ram_with(slots: &[[u8; 220]]) -> Vec<u8> {
        let mut ram_bytes = vec![0u8; (DS_RAM_END - DS_RAM_START) as usize];
        put32(&mut ram_bytes, PARTY_PTR_ADDR, PTR);
        put32(&mut ram_bytes, PTR + layout().count_offset, slots.len() as u32);
        let base = PTR + layout().slots_offset;
        for (i, slot) in slots.iter().enumerate() {
            put_bytes(&mut ram_bytes, base + i as u32 * 220, slot);
        }
        put16(&mut ram_bytes, PTR + ZONE_COPY + 0x30, 443);
        put_bytes(&mut ram_bytes, OVERLAY80_AT, &OVERLAY80_SIG);
        ram_bytes
    }

    fn player(x: f64, y: f64, facing: u8) -> LocalPlayer {
        LocalPlayer {
            zone: 443,
            x,
            y,
            facing,
            sprite: 240,
            moving: false,
        }
    }

    fn ghost(friend: &str, uid: u16, x: f64, y: f64) -> GhostInFront {
        GhostInFront {
            friend: friend.to_string(),
            uid,
            sprite: 240,
            x,
            y,
        }
    }

    fn target(friend: &str) -> TriggerTarget {
        TriggerTarget {
            friend: friend.to_string(),
            uid: 0xc1,
            sprite: 240,
            tile: (7, 18),
        }
    }

    #[test]
    fn the_trigger_finds_only_the_ghost_real_tile_in_front_of_the_player() {
        // The friend stands on tile (7,18) centered at 7.5,18.5; the player on (7,19) facing up.
        let front = find_trigger_target(
            &player(7.5, 19.5, 0),
            &[ghost("ana", 0xc1, 7.5, 18.5)],
        );
        assert_eq!(
            front,
            Some(TriggerTarget {
                friend: "ana".into(),
                uid: 0xc1,
                sprite: 240,
                tile: (7, 18),
            })
        );
        // Facing another direction does not see the ghost.
        assert_eq!(
            find_trigger_target(&player(7.5, 19.5, 1), &[ghost("ana", 0xc1, 7.5, 18.5)]),
            None
        );
        // A ghost on another tile is not the one in front.
        assert_eq!(
            find_trigger_target(&player(7.5, 19.5, 0), &[ghost("ana", 0xc1, 8.5, 18.5)]),
            None
        );
        // Two ghosts in the same tile are ambiguous: never pick one.
        assert_eq!(
            find_trigger_target(
                &player(7.5, 19.5, 0),
                &[ghost("ana", 0xc1, 7.5, 18.5), ghost("bea", 0xc2, 7.5, 18.5)]
            ),
            None
        );
    }

    #[test]
    fn the_trigger_restores_the_ghost_on_the_first_frame_the_script_could_exist() {
        // Live (link-spike.md, spike 4): the game builds the trade ScriptWork while running frame
        // N+1; restoring the grid before N+1 aborts the interaction. So the ghost is restored before
        // frame N+2, and a restore without a script is a missed interaction.
        let mut trigger = GhostTrigger::new();
        let step = trigger.step(10, true, true, false, Some(target("ana")));
        assert_eq!(step.started, Some("ana".to_string()));
        let n1 = trigger.step(11, false, true, false, None);
        assert!(n1.actions.is_empty(), "N+1 must keep the ghost in the tile");
        let missed = trigger.step(12, false, true, false, None);
        assert_eq!(missed.actions, vec![TriggerAction::Restore { uid: 0xc1, sprite: 240 }]);
        assert!(missed.restored && missed.missed);

        // The script started: restored at N+2 too, but not a miss (the bridge must stay armed).
        let mut trigger = GhostTrigger::new();
        trigger.step(20, true, true, false, Some(target("ana")));
        trigger.step(21, false, true, false, None);
        let started = trigger.step(22, false, true, true, None);
        assert!(started.restored && !started.missed);
    }

    #[test]
    fn an_old_outgoing_offer_ending_during_a_selection_does_not_cancel_it() {
        let old = trade_obs("t_old", Role::Proposer, Phase::Offered, Some("game"), false, false);
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        bridge.observe(1, &obs(snap(0, 0, 0), true, vec![old.clone()]), "t_new");
        bridge.observe(2, &obs(snap(0, 0, 0), true, vec![old]), "t_new");
        let ended = trade_obs("t_old", Role::Proposer, Phase::Cancelled, Some("game"), false, false);
        let effects = bridge.observe(3, &obs(snap(1, 2, 0), true, vec![ended]), "t_new");
        assert_eq!(
            effects,
            vec![GameEffect::Offer {
                id: "t_new".into(),
                to: "ana".into(),
                slot: 2
            }]
        );
    }

    #[test]
    fn an_aborted_negotiation_releases_its_trade() {
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        bridge.observe(1, &obs(snap(0, 0, 0), true, vec![]), "t_new");
        bridge.observe(2, &obs(snap(1, 0, 0), true, vec![]), "t_new");
        let effects = bridge.abort(3);
        assert!(effects.contains(&GameEffect::Release { id: "t_new".into() }), "{effects:?}");
        assert!(!bridge.busy());
    }

    #[test]
    fn leaving_a_negotiation_releases_its_trade_to_the_normal_executor() {
        // Prepared, then the friend disconnects: the script ends and the trade id is released so a
        // later commit is written by step 1's executor instead of waiting for a game script.
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        bridge.observe(1, &obs(snap(0, 0, 0), true, vec![]), "t_new");
        bridge.observe(2, &obs(snap(1, 0, 0), true, vec![]), "t_new");
        let prepared = trade_obs("t_new", Role::Proposer, Phase::Answered, Some("game"), false, true);
        let effects = bridge.observe(3, &obs(snap(1, 0, 0), false, vec![prepared]), "t");
        assert_eq!(
            effects,
            vec![
                GameEffect::SetGo(VAR_GO_CANCEL),
                GameEffect::Release { id: "t_new".into() }
            ]
        );
        assert!(!bridge.busy());
    }

    #[test]
    fn only_a_durably_committed_trade_counts_as_committed() {
        let view = |id: &str| crate::trade::protocol::TradeView {
            id: id.to_string(),
            role: Role::Proposer,
            partner: "ana".into(),
            phase: Phase::Confirmed,
            give: None,
            get: None,
            error: None,
            via: Some("game".into()),
        };
        let durable: std::collections::HashSet<String> = ["t_durable".to_string()].into_iter().collect();
        let phase = |_: &str| Some(JournalPhase::Committed);
        let trades = observe_trades(vec![view("t_readable"), view("t_durable")], phase, &durable);
        // The journal line is readable for both, but only the acknowledged commit counts.
        assert!(!trades[0].committed && trades[0].prepared);
        assert!(trades[1].committed && trades[1].prepared);
    }

    #[test]
    fn the_slot_is_judged_only_once_the_game_has_finished_with_it() {
        // B5: the settle window counts emulated frames; a paused emulator ticks the same frame
        // again with wall time passing and must never settle the slot.
        let received = slot_bytes(0x2222, 26);
        let given = slot_bytes(0x1111, 25);
        let other = slot_bytes(0x3333, 27);
        let mut paused = SlotSettle::default();
        assert!(!paused.settled(Some(&given), &received, 40));
        for _ in 0..SLOT_SETTLE_FRAMES + 5 {
            assert!(
                !paused.settled(Some(&given), &received, 40),
                "the same frame ticked again must not settle"
            );
        }
        assert!(!paused.settled(Some(&given), &received, 40 + SLOT_SETTLE_FRAMES - 1));
        assert!(paused.settled(Some(&given), &received, 40 + SLOT_SETTLE_FRAMES));

        let mut settle = SlotSettle::default();
        // The script ended but the game is still updating the party: keep waiting while it changes.
        assert!(!settle.settled(Some(&given), &received, 0));
        assert!(!settle.settled(Some(&given), &received, 100));
        assert!(!settle.settled(Some(&other), &received, 130), "a change restarts the wait");
        assert!(!settle.settled(Some(&other), &received, 130 + SLOT_SETTLE_FRAMES - 1));
        assert!(settle.settled(Some(&other), &received, 130 + SLOT_SETTLE_FRAMES));
        // The received bytes are final at once.
        let mut settle = SlotSettle::default();
        assert!(settle.settled(Some(&received), &received, 0));
        // An unreadable party is never settled and restarts the wait.
        let mut settle = SlotSettle::default();
        assert!(!settle.settled(Some(&given), &received, 0));
        assert!(!settle.settled(None, &received, 50));
        assert!(!settle.settled(Some(&given), &received, SLOT_SETTLE_FRAMES));
        assert!(settle.settled(Some(&given), &received, SLOT_SETTLE_FRAMES + SLOT_SETTLE_FRAMES));
    }

    #[test]
    fn with_no_copy_seen_the_fallback_takes_only_a_pokemon_new_to_the_party() {
        let given = slot_bytes(0x1111, 25);
        let received = slot_bytes(0x2222, 26);
        let entry = entry_for(JournalPhase::Committed, 0x1111, 0x2222, 0, received);
        let flag = battle_flag();
        let copies = GameCopies {
            offer: OfferRecord {
                species: 30,
                trainer_id: 7,
            },
            pids: Vec::new(),
            party_before: vec![0x1111, 0x6666],
        };
        // The scan saw no copy and the game installed its own record (a PID new to the party).
        let native = safe_ram_with(&[slot_bytes(0x5555, 30), slot_bytes(0x6666, 30)]);
        assert!(matches!(
            decide_after_script(&native, layout(), GAME_CODE, Some(&flag), Some(&zones()), &entry, None, Some(&copies)),
            AfterScript::Fallback(_)
        ));
        // An older Pokémon of the same offer that was already in the party is not it.
        let moved = safe_ram_with(&[slot_bytes(0x6666, 30), given]);
        assert!(matches!(
            decide_after_script(&moved, layout(), GAME_CODE, Some(&flag), Some(&zones()), &entry, None, Some(&copies)),
            AfterScript::Blocked(_)
        ));
    }

    #[test]
    fn the_fallback_never_overwrites_an_unrelated_pokemon() {
        let given = slot_bytes(0x1111, 25);
        let received = slot_bytes(0x2222, 26);
        let entry = entry_for(JournalPhase::Committed, 0x1111, 0x2222, 0, received);
        let flag = battle_flag();
        let copies = GameCopies {
            offer: OfferRecord {
                species: 30,
                trainer_id: 7,
            },
            pids: vec![0x5555],
            party_before: vec![0x1111, 0x3333],
        };
        let offer = &copies;
        // The game's own trade record in the slot (injection missed): fallback.
        let record = safe_ram_with(&[slot_bytes(0x5555, 30), slot_bytes(0x3333, 27)]);
        assert!(matches!(
            decide_after_script(&record, layout(), GAME_CODE, Some(&flag), Some(&zones()), &entry, None, Some(offer)),
            AfterScript::Fallback(_)
        ));
        // The given Pokémon still there (the game did not trade): fallback.
        let untouched = safe_ram_with(&[given, slot_bytes(0x3333, 27)]);
        assert!(matches!(
            decide_after_script(&untouched, layout(), GAME_CODE, Some(&flag), Some(&zones()), &entry, None, Some(offer)),
            AfterScript::Fallback(_)
        ));
        // The party was rearranged while waiting: an unrelated Pokémon sits in the slot.
        let moved = safe_ram_with(&[slot_bytes(0x3333, 27), given]);
        match decide_after_script(&moved, layout(), GAME_CODE, Some(&flag), Some(&zones()), &entry, None, Some(offer)) {
            AfterScript::Blocked(err) => assert!(err.contains("slot 0"), "{err}"),
            other => panic!("expected Blocked, got {other:?}"),
        }
        // An older trade Pokémon of the same offer (same species and TID, another PID) moved into
        // the slot is not this animation's copy.
        let owned = safe_ram_with(&[slot_bytes(0x6666, 30), given]);
        assert!(matches!(
            decide_after_script(&owned, layout(), GAME_CODE, Some(&flag), Some(&zones()), &entry, None, Some(offer)),
            AfterScript::Blocked(_)
        ));
        // Without the copies seen this animation only the given Pokémon allows the fallback.
        let record = safe_ram_with(&[slot_bytes(0x5555, 30), slot_bytes(0x3333, 27)]);
        assert!(matches!(
            decide_after_script(&record, layout(), GAME_CODE, Some(&flag), Some(&zones()), &entry, None, None),
            AfterScript::Blocked(_)
        ));
    }

    #[test]
    fn the_trigger_pokes_once_restores_when_the_script_runs_and_times_out_safely() {
        let mut trigger = GhostTrigger::new();
        // Not pressed: nothing.
        assert_eq!(
            trigger.step(0, false, true, false, Some(target("ana"))),
            TriggerStep::default()
        );
        // Pressed with a friend in front: poke grid and script id and report the friend.
        let step = trigger.step(1, true, true, false, Some(target("ana")));
        assert_eq!(
            step.actions,
            vec![TriggerAction::Poke {
                uid: 0xc1,
                sprite: 240,
                tile: (7, 18)
            }]
        );
        assert_eq!(step.started, Some("ana".to_string()));
        // Holding A again the next frame does not poke a second time.
        assert!(trigger.step(2, true, true, false, Some(target("ana"))).actions.is_empty());
        // Once ScriptWork runs (next frame), the grid goes back to the sentinel.
        let restored = trigger.step(3, false, true, true, None);
        assert_eq!(
            restored.actions,
            vec![TriggerAction::Restore { uid: 0xc1, sprite: 240 }]
        );
        assert!(restored.restored);
        // Back to idle: A can trigger again.
        let again = trigger.step(4, true, true, false, Some(target("ana")));
        assert_eq!(again.started, Some("ana".to_string()));

        // If the script never starts, the grid is restored after the safety window.
        assert!(trigger.step(5, false, true, false, None).actions.is_empty());
        let timeout = trigger.step(4 + TRIGGER_WAIT_FRAMES + 1, false, true, false, None);
        assert_eq!(
            timeout.actions,
            vec![TriggerAction::Restore { uid: 0xc1, sprite: 240 }]
        );

        // Shared world off: never poke, and restore a pending poke.
        let mut off = GhostTrigger::new();
        assert_eq!(
            off.step(0, true, false, false, Some(target("ana"))),
            TriggerStep::default()
        );
        off.step(1, true, true, false, Some(target("ana")));
        let restored = off.step(2, false, false, false, None);
        assert_eq!(
            restored.actions,
            vec![TriggerAction::Restore { uid: 0xc1, sprite: 240 }]
        );
        // No ghost in front: no poke even with A pressed.
        let mut none = GhostTrigger::new();
        assert_eq!(
            none.step(0, true, true, false, None),
            TriggerStep::default()
        );
    }

    fn ghost_ram() -> Vec<u8> {
        let mut ram_bytes = vec![0u8; 0x0028_8000];
        let other = super::super::pos::FIELD_OBJECT_BASE;
        put32(&mut ram_bytes, other + 0x04, 3);
        put16(&mut ram_bytes, other + 0x0c, 2);
        put32(&mut ram_bytes, other + 0x10, 77);
        put16(&mut ram_bytes, other + 0x40, 11);
        put16(&mut ram_bytes, other + 0x44, 16);
        let base = other + 10 * super::super::pos::FIELD_OBJECT_STRIDE;
        put32(&mut ram_bytes, base + 0x04, 3);
        put16(&mut ram_bytes, base + 0x0c, 0xc1);
        put32(&mut ram_bytes, base + 0x10, 240);
        put16(&mut ram_bytes, base + 0x18, 0);
        put16(&mut ram_bytes, base + 0x40, 200);
        put16(&mut ram_bytes, base + 0x44, 200);
        ram_bytes
    }

    #[test]
    fn the_trigger_writes_only_the_ghost_grid_and_script_id() {
        let ram_bytes = ghost_ram();
        let base = super::super::pos::FIELD_OBJECT_BASE + 10 * super::super::pos::FIELD_OBJECT_STRIDE;
        let poke = plan_trigger_writes(
            &ram_bytes,
            &[TriggerAction::Poke {
                uid: 0xc1,
                sprite: 240,
                tile: (7, 18),
            }],
        );
        let mut after = ram_bytes.clone();
        for write in &poke {
            put_bytes(&mut after, write.addr, &write.bytes);
        }
        assert_eq!(u16::from_le_bytes([after[off(base + 0x18)], after[off(base + 0x18) + 1]]), 10250);
        assert_eq!(u32::from_le_bytes(after[off(base + 0x40)..off(base + 0x40) + 4].try_into().unwrap()), 7);
        assert_eq!(u32::from_le_bytes(after[off(base + 0x44)..off(base + 0x44) + 4].try_into().unwrap()), 18);
        // Only the ghost object's grid/script fields changed.
        let mut before_rest = ram_bytes.clone();
        before_rest[off(base)..off(base + 0x100)].copy_from_slice(&after[off(base)..off(base + 0x100)]);
        assert_eq!(before_rest, after, "nothing outside the ghost slot changed");

        let restore = plan_trigger_writes(
            &after,
            &[TriggerAction::Restore {
                uid: 0xc1,
                sprite: 240,
            }],
        );
        let mut back = after.clone();
        for write in &restore {
            put_bytes(&mut back, write.addr, &write.bytes);
        }
        assert_eq!(u32::from_le_bytes(back[off(base + 0x40)..off(base + 0x40) + 4].try_into().unwrap()), 200);
        assert_eq!(u32::from_le_bytes(back[off(base + 0x44)..off(base + 0x44) + 4].try_into().unwrap()), 200);
        assert_eq!(
            u16::from_le_bytes([back[off(base + 0x18)], back[off(base + 0x18) + 1]]),
            0,
            "the ghost's script id goes back to none"
        );
        // A ghost object with the wrong sprite is never touched.
        assert!(plan_trigger_writes(
            &ram_bytes,
            &[TriggerAction::Poke {
                uid: 0xc1,
                sprite: 239,
                tile: (7, 18)
            }]
        )
        .is_empty());
    }

    fn script_ram(picked: u16, slot: u16, go: u16) -> Vec<u8> {
        let mut ram_bytes = vec![0u8; (DS_RAM_END - DS_RAM_START) as usize];
        let base = 0x0228_CB4C;
        put32(&mut ram_bytes, base, link_contract::SCRIPT_WORK_MAGIC);
        put16(&mut ram_bytes, base + 4, TRADE_SCRIPT_ID);
        put16(&mut ram_bytes, base + 0x9C, picked);
        put16(&mut ram_bytes, base + 0xBC, slot);
        put16(&mut ram_bytes, base + 0xBE, go);
        ram_bytes
    }

    #[test]
    fn the_trade_script_variables_are_read_from_the_active_script_work() {
        let mut ram_bytes = script_ram(1, 2, 0);
        let script = read_script(&ram_bytes).expect("trade script work");
        assert_eq!(script.base, 0x0228_CB4C);
        assert_eq!((script.picked, script.slot, script.go), (1, 2, 0));
        // The Name Rater script is not the trade script.
        put16(&mut ram_bytes, 0x0228_CB4C + 4, 2225);
        assert_eq!(read_script(&ram_bytes), None);
    }

    #[test]
    fn the_link_menu_choice_is_read_with_the_script_variables() {
        let mut ram_bytes = script_ram(0, 0, 0);
        put16(&mut ram_bytes, 0x0228_CB4C + 0xC0, CHOICE_BATTLE);
        assert_eq!(read_script(&ram_bytes).expect("script").choice, CHOICE_BATTLE);
        put16(&mut ram_bytes, 0x0228_CB4C + 0xC0, CHOICE_TRADE);
        assert_eq!(read_script(&ram_bytes).expect("script").choice, CHOICE_TRADE);
    }

    #[test]
    fn choosing_battle_hands_the_script_to_the_battle_bridge_instead_of_trading() {
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        let combatir = Some(ScriptSnapshot {
            base: 0x0228_CB4C,
            picked: 0,
            slot: 0,
            go: 0,
            choice: CHOICE_BATTLE,
        });
        let handed = bridge.observe(1, &obs(combatir, true, vec![]), "t_new");
        assert_eq!(handed, vec![GameEffect::Battle { friend: "ana".into() }]);
        assert!(!bridge.busy(), "the trade bridge stops driving this script");

        // The menu is still open: no offer and no handoff yet.
        let mut menu = GameBridge::new();
        menu.arm("ana".into(), 0);
        let open = Some(ScriptSnapshot {
            base: 0x0228_CB4C,
            picked: 0,
            slot: 0,
            go: 0,
            choice: 0,
        });
        assert!(menu.observe(1, &obs(open, true, vec![]), "t_new").is_empty());
        // Choosing Intercambiar then proceeds with the trade flow exactly as before.
        let trade = snap(1, 2, 0);
        assert_eq!(
            menu.observe(2, &obs(trade, true, vec![]), "t_new"),
            vec![GameEffect::Offer {
                id: "t_new".into(),
                to: "ana".into(),
                slot: 2,
            }]
        );
        // B cancel (0xFFFE) ends the script: nothing is offered.
        let mut cancel = GameBridge::new();
        cancel.arm("ana".into(), 0);
        let cancelled = Some(ScriptSnapshot {
            base: 0x0228_CB4C,
            picked: 0,
            slot: 0,
            go: 0,
            choice: 0xFFFE,
        });
        assert!(cancel.observe(1, &obs(cancelled, true, vec![]), "t_new").is_empty());
        assert!(!cancel.busy());
    }

    fn trade_obs(
        id: &str,
        role: Role,
        phase: Phase,
        via: Option<&str>,
        committed: bool,
        prepared: bool,
    ) -> GameTradeObs {
        GameTradeObs {
            id: id.to_string(),
            partner: "ana".into(),
            role,
            phase,
            via: via.map(str::to_string),
            committed,
            prepared,
        }
    }

    fn obs(script: Option<ScriptSnapshot>, friend_present: bool, trades: Vec<GameTradeObs>) -> GameObservation {
        GameObservation {
            script,
            friend_present,
            trades,
        }
    }

    fn snap(picked: u16, slot: u16, go: u16) -> Option<ScriptSnapshot> {
        Some(ScriptSnapshot {
            base: 0x0228_CB4C,
            picked,
            slot,
            go,
            choice: CHOICE_TRADE,
        })
    }

    #[test]
    fn an_earlier_cancelled_in_game_trade_does_not_cancel_a_new_selection() {
        let stale = trade_obs("t_old", Role::Proposer, Phase::Cancelled, Some("game"), false, false);
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        bridge.observe(1, &obs(snap(0, 0, 0), true, vec![stale.clone()]), "t_new");
        assert!(bridge.observe(2, &obs(snap(0, 0, 0), true, vec![stale.clone()]), "t_new").is_empty());
        let effects = bridge.observe(3, &obs(snap(1, 2, 0), true, vec![stale]), "t_new");
        assert_eq!(
            effects,
            vec![GameEffect::Offer {
                id: "t_new".into(),
                to: "ana".into(),
                slot: 2
            }]
        );
    }

    #[test]
    fn a_friend_offer_cancelled_while_the_party_screen_waits_ends_the_script() {
        let open = trade_obs("t_in", Role::Partner, Phase::Offered, Some("game"), false, false);
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        bridge.observe(1, &obs(snap(0, 0, 0), true, vec![open]), "t_new");
        bridge.observe(2, &obs(snap(0, 0, 0), true, vec![]), "t_new");
        let gone = trade_obs("t_in", Role::Partner, Phase::Cancelled, Some("game"), false, false);
        let effects = bridge.observe(3, &obs(snap(0, 0, 0), true, vec![gone]), "t_new");
        assert_eq!(effects, vec![GameEffect::SetGo(VAR_GO_CANCEL)]);
    }

    #[test]
    fn an_earlier_saved_trade_never_stands_in_for_a_new_offer() {
        let old = trade_obs("t_old", Role::Proposer, Phase::Saved, Some("game"), true, true);
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        bridge.observe(1, &obs(snap(0, 0, 0), true, vec![old.clone()]), "t_new");
        let offered = bridge.observe(2, &obs(snap(1, 0, 0), true, vec![old.clone()]), "t_new");
        assert!(matches!(offered.as_slice(), [GameEffect::Offer { id, .. }] if id == "t_new"));
        // The new offer is not in the trade list yet: the old committed trade must not start one.
        for frame in 3..10 {
            let effects = bridge.observe(frame, &obs(snap(1, 0, 0), true, vec![old.clone()]), "t");
            assert!(effects.is_empty(), "frame {frame}: {effects:?}");
        }
    }

    #[test]
    fn picking_answers_an_open_in_game_offer_from_the_friend_instead_of_offering() {
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        // Armed: nothing until the script stands in RAM.
        assert!(bridge.observe(1, &obs(None, true, vec![]), "t_new").is_empty());
        assert!(bridge.observe(2, &obs(snap(0, 0, 0), true, vec![]), "t_new").is_empty());

        // The friend's in-game offer is open to us: picking answers it with our slot.
        let incoming = trade_obs("t_friend", Role::Partner, Phase::Offered, Some("game"), false, false);
        let effects = bridge.observe(3, &obs(snap(1, 2, 0), true, vec![incoming]), "t_new");
        assert_eq!(
            effects,
            vec![GameEffect::Answer {
                id: "t_friend".into(),
                slot: 2
            }]
        );
        // A normal Binder offer is not an in-game offer: we send our own.
        let mut other = GameBridge::new();
        other.arm("ana".into(), 0);
        other.observe(1, &obs(snap(0, 0, 0), true, vec![]), "t_new");
        let binder = trade_obs("t_binder", Role::Partner, Phase::Offered, None, false, false);
        let effects = other.observe(2, &obs(snap(1, 1, 0), true, vec![binder]), "t_new");
        assert_eq!(
            effects,
            vec![GameEffect::Offer {
                id: "t_new".into(),
                to: "ana".into(),
                slot: 1
            }]
        );
    }

    #[test]
    fn the_proposer_confirms_automatically_and_var_go_is_one_only_after_commit() {
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        bridge.observe(1, &obs(snap(0, 0, 0), true, vec![]), "t_new");
        let effects = bridge.observe(2, &obs(snap(1, 0, 0), true, vec![]), "t_new");
        assert_eq!(
            effects,
            vec![GameEffect::Offer {
                id: "t_new".into(),
                to: "ana".into(),
                slot: 0
            }]
        );

        // Offered: still waiting, no confirm, no VAR_GO.
        let offered = trade_obs("t_new", Role::Proposer, Phase::Offered, Some("game"), false, false);
        assert!(bridge.observe(3, &obs(snap(1, 0, 0), true, vec![offered]), "t").is_empty());

        // Both picked: the proposer confirms without a page click (once).
        let answered = trade_obs("t_new", Role::Proposer, Phase::Answered, Some("game"), false, false);
        let effects = bridge.observe(4, &obs(snap(1, 0, 0), true, vec![answered.clone()]), "t");
        assert_eq!(effects, vec![GameEffect::Confirm { id: "t_new".into() }]);
        assert!(bridge.observe(5, &obs(snap(1, 0, 0), true, vec![answered]), "t").is_empty());

        // Data exchanged but NOT durably committed: no VAR_GO yet.
        let in_doubt = trade_obs("t_new", Role::Proposer, Phase::Confirmed, Some("game"), false, true);
        assert!(bridge.observe(6, &obs(snap(1, 0, 0), true, vec![in_doubt]), "t").is_empty());

        // Committed: VAR_GO=1 and injection starts.
        let committed = trade_obs("t_new", Role::Proposer, Phase::Confirmed, Some("game"), true, true);
        let effects = bridge.observe(7, &obs(snap(1, 0, 0), true, vec![committed]), "t");
        assert_eq!(
            effects,
            vec![
                GameEffect::SetGo(1),
                GameEffect::BeginInject {
                    id: "t_new".into(),
                    slot: 0,
                    friend: "ana".into()
                }
            ]
        );
        // While the script runs with VAR_GO=1, no repeat write.
        assert!(bridge.observe(8, &obs(snap(1, 0, 1), true, vec![]), "t").is_empty());
        // When the script ends, verify the slot (or fall back to the executor).
        let done = bridge.observe(9, &obs(None, true, vec![]), "t");
        assert_eq!(
            done,
            vec![GameEffect::Verify {
                id: "t_new".into(),
                slot: 0
            }]
        );
    }

    #[test]
    fn timeout_decline_failure_and_friend_leaving_end_the_script_and_cancel_before_prepare() {
        // Timeout waiting for the friend.
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        bridge.observe(1, &obs(snap(0, 0, 0), true, vec![]), "t_new");
        bridge.observe(2, &obs(snap(1, 0, 0), true, vec![]), "t_new");
        let offered = trade_obs("t_new", Role::Proposer, Phase::Offered, Some("game"), false, false);
        assert!(bridge.observe(3, &obs(snap(1, 0, 0), true, vec![offered.clone()]), "t").is_empty());
        assert!(bridge
            .observe(3 + WAIT_TIMEOUT_FRAMES - 1, &obs(snap(1, 0, 0), true, vec![offered.clone()]), "t")
            .is_empty());
        let timed_out = bridge.observe(3 + WAIT_TIMEOUT_FRAMES, &obs(snap(1, 0, 0), true, vec![offered]), "t");
        assert_eq!(
            timed_out,
            vec![
                GameEffect::SetGo(2),
                GameEffect::Cancel {
                    id: "t_new".into()
                },
                GameEffect::Release {
                    id: "t_new".into()
                }
            ]
        );

        // A prepared trade is not cancelled (step 1's cancel rules), but the script still ends.
        let mut prepared = GameBridge::new();
        prepared.arm("ana".into(), 0);
        prepared.observe(1, &obs(snap(0, 0, 0), true, vec![]), "t_new");
        prepared.observe(2, &obs(snap(1, 0, 0), true, vec![]), "t_new");
        let in_doubt = trade_obs("t_new", Role::Proposer, Phase::Answered, Some("game"), false, true);
        prepared.observe(3, &obs(snap(1, 0, 0), true, vec![in_doubt.clone()]), "t");
        let effects = prepared.observe(3 + WAIT_TIMEOUT_FRAMES, &obs(snap(1, 0, 0), true, vec![in_doubt]), "t");
        assert_eq!(
            effects,
            vec![GameEffect::SetGo(2), GameEffect::Release { id: "t_new".into() }]
        );

        // Cancelled, declined or failed trade: VAR_GO=2 and release (the trade is already terminal).
        for phase in [Phase::Cancelled, Phase::Declined, Phase::Failed] {
            let mut bridge = GameBridge::new();
            bridge.arm("ana".into(), 0);
            bridge.observe(1, &obs(snap(0, 0, 0), true, vec![]), "t_new");
            bridge.observe(2, &obs(snap(1, 0, 0), true, vec![]), "t_new");
            let ended = trade_obs("t_new", Role::Proposer, phase, Some("game"), false, false);
            let effects = bridge.observe(3, &obs(snap(1, 0, 0), true, vec![ended]), "t");
            assert_eq!(
                effects,
                vec![GameEffect::SetGo(2), GameEffect::Release { id: "t_new".into() }],
                "{phase:?}"
            );
        }

        // The friend leaving the room while waiting cancels before prepare.
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        bridge.observe(1, &obs(snap(0, 0, 0), true, vec![]), "t_new");
        bridge.observe(2, &obs(snap(1, 0, 0), true, vec![]), "t_new");
        let offered = trade_obs("t_new", Role::Proposer, Phase::Offered, Some("game"), false, false);
        bridge.observe(3, &obs(snap(1, 0, 0), true, vec![offered.clone()]), "t");
        let left = bridge.observe(4, &obs(snap(1, 0, 0), false, vec![offered]), "t");
        assert_eq!(
            left,
            vec![
                GameEffect::SetGo(2),
                GameEffect::Cancel {
                    id: "t_new".into()
                },
                GameEffect::Release {
                    id: "t_new".into()
                }
            ]
        );
    }

    #[test]
    fn cancelling_the_party_screen_or_the_trigger_times_out_to_idle() {
        let mut bridge = GameBridge::new();
        bridge.arm("ana".into(), 0);
        // No script appears after the trigger poke: idle after the wait window.
        assert!(bridge.observe(ARM_WAIT_FRAMES + 1, &obs(None, true, vec![]), "t").is_empty());
        assert!(!bridge.busy(), "the armed wait expires");
        // Script appears, then the player cancels the party select (script ends, picked=0): idle,
        // no trade and no VAR_GO write.
        bridge.arm("bea".into(), 10);
        bridge.observe(11, &obs(snap(0, 0, 0), true, vec![]), "t");
        let effects = bridge.observe(12, &obs(None, true, vec![]), "t");
        assert!(effects.is_empty());
        assert!(!bridge.busy());
        let _ = BOUNDLESS;
    }

    #[test]
    fn a_received_copy_is_overwritten_only_once_the_game_has_finished_building_it() {
        // The game builds its 220-byte copy over several frames and the checksum covers only
        // bytes 0x08..0x87: a copy that already matches may still get its tail written. Writing
        // then leaves a hybrid record (link-spike.md, spike 5), so a match is overwritten only
        // when it held the same 220 bytes on the previous frame too.
        let addr = 0x0229_0180;
        let building = vec![RamWrite { addr, bytes: vec![0xAA; 220] }];
        let ram_at = |tail: u8| {
            let mut ram = vec![0u8; (DS_RAM_END - DS_RAM_START) as usize];
            let mut copy = slot_bytes(0x1111, 25);
            copy[0x88..].fill(tail);
            put_bytes(&mut ram, addr, &copy);
            ram
        };
        let mut stable = StableCopies::default();
        assert!(stable.filter(1, &ram_at(0), building.clone()).is_empty(), "first sight: wait");
        assert!(stable.filter(2, &ram_at(1), building.clone()).is_empty(), "tail changed: wait");
        assert_eq!(stable.filter(3, &ram_at(1), building.clone()), building, "unchanged: write");
        // A match that disappears and comes back is new again.
        assert!(stable.filter(4, &ram_at(1), Vec::new()).is_empty());
        assert!(stable.filter(5, &ram_at(1), building.clone()).is_empty());
        assert_eq!(stable.filter(6, &ram_at(1), building.clone()), building);

        // B5: the emulator paused ticks the same emulated frame again; two samples of one frame
        // are not a stable copy and never write.
        let mut paused = StableCopies::default();
        assert!(paused.filter(7, &ram_at(1), building.clone()).is_empty(), "first sample");
        for _ in 0..8 {
            assert!(
                paused.filter(7, &ram_at(1), building.clone()).is_empty(),
                "the same frame ticked again is ignored"
            );
        }
        assert_eq!(paused.filter(8, &ram_at(1), building.clone()), building, "next frame: write");
    }

    #[test]
    fn the_received_scan_writes_every_matching_copy_outside_both_party_ranges() {
        let mut ram_bytes = vec![0u8; (DS_RAM_END - DS_RAM_START) as usize];
        let ptr = 0x0223_9CC4u32;
        put32(&mut ram_bytes, PARTY_PTR_ADDR, ptr);
        let offer = OfferRecord {
            species: 25,
            trainer_id: 7,
        };
        // PID 0x1111 -> shuffle index 0, so the species/TID live in the first physical block.
        let matching = slot_bytes(0x1111, 25);
        let received = slot_bytes(0x2222, 26);
        let first = 0x021C_924C;
        let second = 0x0229_0180;
        put_bytes(&mut ram_bytes, first, &matching);
        put_bytes(&mut ram_bytes, second, &matching);
        // A valid matching record inside the primary party range is excluded.
        put_bytes(&mut ram_bytes, ptr + 0x197F8 + 220, &matching);
        // And inside the shadow party range.
        put_bytes(&mut ram_bytes, ptr + 0x5FC1C, &matching);
        // Right species/TID but a bad checksum (byte 0x80 is outside the first block): rejected.
        let mut bad = matching;
        bad[0x80] ^= 0xFF;
        put_bytes(&mut ram_bytes, 0x0221_0000, &bad);
        // The received record itself (different species) is not a match.
        put_bytes(&mut ram_bytes, 0x0222_0000, &received);

        let writes = plan_received_writes(&ram_bytes, offer, &received);
        let addrs: Vec<u32> = writes.iter().map(|w| w.addr).collect();
        assert_eq!(addrs, vec![first, second]);
        for write in &writes {
            assert_eq!(write.bytes, received.to_vec());
        }
        let mut after = ram_bytes.clone();
        for write in &writes {
            put_bytes(&mut after, write.addr, &write.bytes);
        }
        // The excluded and invalid copies stay as they were.
        assert_eq!(
            &after[off(ptr + 0x197F8 + 220)..off(ptr + 0x197F8 + 220) + 220],
            matching.as_slice()
        );
        assert_eq!(&after[off(0x0221_0000)..off(0x0221_0000) + 220], bad.as_slice());
        // After the overwrite no matching copy remains.
        assert!(plan_received_writes(&after, offer, &received).is_empty());
    }

    fn entry_for(phase: JournalPhase, given_pid: u32, received_pid: u32, slot: u8, received: [u8; 220]) -> Entry {
        Entry {
            id: "t1".into(),
            partner: "ana".into(),
            slot,
            given_pid,
            given_bytes: hex_encode(&slot_bytes(given_pid, 25)),
            received_pid,
            received_bytes: hex_encode(&received),
            phase,
            received_slot: 0,
            role: "proposer".into(),
            save: SaveIdentity::default(),
        }
    }

    #[test]
    fn the_script_end_marks_written_when_the_slot_matches_and_falls_back_when_injection_missed() {
        let given = slot_bytes(0x1111, 25);
        let received = slot_bytes(0x2222, 26);
        let entry = entry_for(JournalPhase::Committed, 0x1111, 0x2222, 0, received);
        let flag = battle_flag();

        // Injection worked: the game left the received bytes in the slot -> mark written, no write.
        let mut ram_equal = safe_ram_with(&[received, given]);
        assert_eq!(
            decide_after_script(&ram_equal, layout(), GAME_CODE, Some(&flag), Some(&zones()), &entry, None, None),
            AfterScript::MarkWritten {
                addr: PTR + layout().slots_offset,
                slot: 0
            }
        );

        // Injection missed: the game left its own trade record (or the given mon) in the slot ->
        // the executor raw write is planned for the chosen slot.
        ram_equal = safe_ram_with(&[given, slot_bytes(0x3333, 25)]);
        match decide_after_script(
            &ram_equal,
            layout(),
            GAME_CODE,
            Some(&flag),
            Some(&zones()),
            &entry,
            None, None,
        ) {
            AfterScript::Fallback(plan) => {
                assert_eq!(plan.addr, PTR + layout().slots_offset);
                assert_eq!(plan.slot, 0);
                assert_eq!(plan.bytes, received.to_vec());
            }
            other => panic!("expected a fallback write, got {other:?}"),
        }

        // The safe-state gate still applies to the fallback write.
        let mut menu = safe_ram_with(&[given, slot_bytes(0x3333, 25)]);
        put_bytes(&mut menu, PARTY_OVERLAY_AT, &PARTY_OVERLAY_SIG);
        assert!(matches!(
            decide_after_script(&menu, layout(), GAME_CODE, Some(&flag), Some(&zones()), &entry, None, None),
            AfterScript::Wait(_)
        ));

        // A received PID already in another party slot blocks the write.
        let dup = safe_ram_with(&[given, received, slot_bytes(0x4444, 25)]);
        let dup_entry = entry_for(JournalPhase::Committed, 0x1111, 0x2222, 0, received);
        match decide_after_script(&dup, layout(), GAME_CODE, Some(&flag), Some(&zones()), &dup_entry, None, None) {
            AfterScript::Blocked(err) => assert!(err.contains("duplicate"), "{err}"),
            other => panic!("expected Blocked, got {other:?}"),
        }
        let _ = DUPLICATE_ERROR;

        // An already-written/saved entry needs nothing.
        for phase in [JournalPhase::Written, JournalPhase::Saved] {
            let done = entry_for(phase, 0x1111, 0x2222, 0, received);
            assert_eq!(
                decide_after_script(&ram_equal, layout(), GAME_CODE, Some(&flag), Some(&zones()), &done, None, None),
                AfterScript::AlreadyWritten
            );
        }
        // A non-committed entry is refused.
        let prepared = entry_for(JournalPhase::Prepared, 0x1111, 0x2222, 0, received);
        assert!(matches!(
            decide_after_script(&ram_equal, layout(), GAME_CODE, Some(&flag), Some(&zones()), &prepared, None, None),
            AfterScript::Refuse(_)
        ));
        let _ = (executor::DUPLICATE_ERROR, VAR_PICKED, VAR_SLOT, VAR_GO);
    }

    // ---------------------------------------------------------------- trade trainer name

    const TRAINER_BASE: u32 = 0x0229_02F0;

    fn name_field_bytes(words: &[u16]) -> Vec<u8> {
        let mut field = [0xffffu16; 8];
        field[..words.len()].copy_from_slice(words);
        field.into_iter().flat_map(u16::to_le_bytes).collect()
    }

    /// Writes the name field the way the live dump held it: units, `0xFFFF` terminator, then
    /// the leftover `0x0000` / `0xFFFF` padding (never all `0xFFFF`).
    fn put_trainer_name(ram: &mut [u8], addr: u32, name: &str) {
        let units: Vec<u16> = name.encode_utf16().collect();
        assert!(units.len() <= PARTNER_NAME_UNITS);
        let mut field = [0xffffu16; 8];
        field[..units.len()].copy_from_slice(&units);
        if units.len() + 1 < 8 {
            field[units.len() + 1] = 0;
        }
        for (i, unit) in field.iter().enumerate() {
            put16(ram, addr + i as u32 * 2, *unit);
        }
    }

    fn put_player_info_sig(ram: &mut [u8], addr: u32) {
        put32(ram, addr + 0x10, 0);
        put32(ram, addr + 0x14, 0);
        // The live trade trainer (e2e, both ROMs): region u8 2 then version u8 0x17 (B2).
        put_bytes(ram, addr + 0x1A, &[2, 0x17]);
        put_bytes(ram, addr + 0x1D, &[1]);
    }

    fn trainer_ram(addr: u32, name: &str) -> Vec<u8> {
        let mut ram_bytes = vec![0u8; (DS_RAM_END - DS_RAM_START) as usize];
        put_trainer_name(&mut ram_bytes, addr, name);
        put_player_info_sig(&mut ram_bytes, addr);
        ram_bytes
    }

    #[test]
    fn the_partner_name_encoder_matches_the_games_name_field() {
        // ASCII.
        assert_eq!(
            encode_partner_name("Beto"),
            Some([
                0x42, 0x65, 0x74, 0x6f, 0xffff, 0xffff, 0xffff, 0xffff
            ])
        );
        // Accents stay BMP and within the field.
        assert_eq!(
            encode_partner_name("José"),
            Some([
                0x4a, 0x6f, 0x73, 0xe9, 0xffff, 0xffff, 0xffff, 0xffff
            ])
        );
        // Exactly 7 units: terminator in the last slot.
        assert_eq!(
            encode_partner_name("Maximil"),
            Some([
                0x4d, 0x61, 0x78, 0x69, 0x6d, 0x69, 0x6c, 0xffff
            ])
        );
        // Longer than 7: truncated to 7 units.
        assert_eq!(encode_partner_name("Maximiliano"), encode_partner_name("Maximil"));
        // A surrogate pair that would cross the 7-unit boundary is dropped whole.
        assert_eq!(encode_partner_name("abcdefg😀"), encode_partner_name("abcdefg"));
        assert_eq!(
            encode_partner_name("abcdefg😀"),
            Some([0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0xffff])
        );
        // A pair that fits exactly stays whole.
        assert_eq!(
            encode_partner_name("abcde😀x"),
            Some([0x61, 0x62, 0x63, 0x64, 0x65, 0xd83d, 0xde00, 0xffff])
        );
        // Forbidden code units are stripped; nothing visible left is no name.
        assert_eq!(encode_partner_name(""), None);
        assert_eq!(encode_partner_name("\u{F000}"), None);
        assert_eq!(
            encode_partner_name("Be\u{F000}to"),
            encode_partner_name("Beto")
        );
    }

    #[test]
    fn the_trainer_name_scan_plans_the_unique_signed_player_info() {
        let addr = TRAINER_BASE;
        let ram_bytes = trainer_ram(addr, "Lilly");
        let write = plan_trainer_name_write(&ram_bytes, "Lilly", "Beto")
            .expect("the unique signed PlayerInfo is found");
        assert_eq!(write.addr, addr);
        assert_eq!(
            write.bytes,
            name_field_bytes(&[0x42, 0x65, 0x74, 0x6f]),
            "the friend's encoded 8-unit field is written"
        );
        // Only the name field changes: the PlayerInfo signature bytes are untouched.
        let mut after = ram_bytes.clone();
        put_bytes(&mut after, write.addr, &write.bytes);
        assert_eq!(
            u16_ram(&after, off(addr)),
            0x42,
            "the write starts at the name field"
        );
        assert_eq!(u16_ram(&after, off(addr + 8)), 0xffff);
        assert_eq!(u16_ram(&after, off(addr + 14)), 0xffff);
        for (at, len) in [(0x10u32, 4usize), (0x14, 4), (0x1A, 2), (0x1D, 1)] {
            assert_eq!(
                after[off(addr + at)..off(addr + at) + len],
                ram_bytes[off(addr + at)..off(addr + at) + len],
                "signature offset 0x{at:X} is untouched"
            );
        }
    }

    #[test]
    fn trainer_encoding_strips_reserved_words_and_never_splits_a_pair() {
        assert_eq!(encode_partner_name("\u{fffe}\u{ffff}\u{f000}"), None);
        assert_eq!(encode_partner_name("José\u{ffff}\u{fffe}"), encode_partner_name("José"));
        assert_eq!(encode_partner_name("abcdef😀"), encode_partner_name("abcdef"));
    }

    #[test]
    fn trainer_write_rejects_a_partial_party_overlap() {
        let ptr = 0x0220_0000;
        for offset in [PARTY_PRIMARY_OFFSET, PARTY_SHADOW_OFFSET] {
            let mut data = trainer_ram(ptr + offset - 14, "Lilly");
            put32(&mut data, PARTY_PTR_ADDR, ptr);
            assert!(plan_trainer_name_write(&data, "Lilly", "Ana").is_none(), "offset {offset:#x}");
        }
    }

    #[test]
    fn the_trainer_name_scan_needs_exactly_one_signed_match_outside_the_party() {
        let addr = TRAINER_BASE;
        let valid = trainer_ram(addr, "Lilly");
        assert!(plan_trainer_name_write(&valid, "Lilly", "Beto").is_some());
        // A different expected name (another ROM's trade record) does not match.
        assert!(plan_trainer_name_write(&valid, "Lyra", "Beto").is_none());
        // An unencodable friend name never writes.
        assert!(plan_trainer_name_write(&valid, "Lilly", "").is_none());
        assert!(plan_trainer_name_write(&valid, "Lilly", "\u{F000}").is_none());
        // Zero matches.
        let empty = vec![0u8; (DS_RAM_END - DS_RAM_START) as usize];
        assert!(plan_trainer_name_write(&empty, "Lilly", "Beto").is_none());
        // Two signed copies: ambiguous, no write.
        let mut twice = valid.clone();
        put_trainer_name(&mut twice, 0x0214_1120, "Lilly");
        put_player_info_sig(&mut twice, 0x0214_1120);
        assert!(plan_trainer_name_write(&twice, "Lilly", "Beto").is_none());
        // A name field that continues past "Lilly" is not a match (no terminator there).
        let mut longer = valid.clone();
        put16(&mut longer, addr + 5 * 2, 0x78);
        assert!(plan_trainer_name_write(&longer, "Lilly", "Beto").is_none());
        // The PlayerInfo signature is required field by field.
        for (at, bytes) in [
            (0x10usize, vec![1u8, 0, 0, 0]),
            (0x14, vec![1, 0, 0, 0]),
            (0x1A, vec![3, 0]),
            (0x1D, vec![0]),
        ] {
            let mut bad = valid.clone();
            put_bytes(&mut bad, addr + at as u32, &bytes);
            assert!(
                plan_trainer_name_write(&bad, "Lilly", "Beto").is_none(),
                "signature offset 0x{at:X} must be checked"
            );
        }
        // A signed name field inside the primary or shadow party range is never a target.
        let ptr = 0x0220_0000u32;
        for offset in [PARTY_PRIMARY_OFFSET, PARTY_SHADOW_OFFSET] {
            let inside = ptr + offset + 0x100;
            let mut ram_bytes = vec![0u8; (DS_RAM_END - DS_RAM_START) as usize];
            put32(&mut ram_bytes, PARTY_PTR_ADDR, ptr);
            put_trainer_name(&mut ram_bytes, inside, "Lilly");
            put_player_info_sig(&mut ram_bytes, inside);
            assert!(
                plan_trainer_name_write(&ram_bytes, "Lilly", "Beto").is_none(),
                "party range at +0x{offset:X} is excluded"
            );
            // A second, outside copy is still the unique target (the party copy is ignored).
            put_trainer_name(&mut ram_bytes, addr, "Lilly");
            put_player_info_sig(&mut ram_bytes, addr);
            let write = plan_trainer_name_write(&ram_bytes, "Lilly", "Beto")
                .expect("the outside copy is the only eligible match");
            assert_eq!(write.addr, addr);
        }
    }

    #[test]
    fn the_friend_name_is_written_once_inside_the_animation_window() {
        let ram_bytes = trainer_ram(TRAINER_BASE, "Lilly");
        let started = 1000u64;
        let mut state = TradeTrainerName::default();
        // Not before started+120 (the game's InitSide branch runs around frames 49-60).
        for elapsed in [0u64, 1, 60, 119] {
            assert_eq!(
                state.step(started + elapsed, started, &ram_bytes, "Lilly", "Beto"),
                TrainerNameStep::Wait,
                "elapsed {elapsed}"
            );
        }
        let write = match state.step(started + 120, started, &ram_bytes, "Lilly", "Beto") {
            TrainerNameStep::Write(write) => write,
            other => panic!("expected the write at started+120, got {other:?}"),
        };
        assert_eq!(write.addr, TRAINER_BASE);
        assert_eq!(write.bytes, name_field_bytes(&[0x42, 0x65, 0x74, 0x6f]));
        // Once only, for the rest of the window and beyond.
        for elapsed in [121u64, 200, SCAN_FRAMES, SCAN_FRAMES + 1, 2000] {
            assert_eq!(
                state.step(started + elapsed, started, &ram_bytes, "Lilly", "Beto"),
                TrainerNameStep::Wait,
                "elapsed {elapsed}"
            );
        }
        // The last scanned frame can still write when the PlayerInfo appears late.
        let empty = vec![0u8; (DS_RAM_END - DS_RAM_START) as usize];
        let mut late = TradeTrainerName::default();
        assert_eq!(
            late.step(started + 119, started, &empty, "Lilly", "Beto"),
            TrainerNameStep::Wait
        );
        assert!(matches!(
            late.step(started + 340, started, &ram_bytes, "Lilly", "Beto"),
            TrainerNameStep::Write(_)
        ));
    }

    #[test]
    fn the_window_closes_keeping_the_rom_name_when_no_unique_match_appears() {
        let empty = vec![0u8; (DS_RAM_END - DS_RAM_START) as usize];
        let started = 500u64;
        let mut state = TradeTrainerName::default();
        for elapsed in [0u64, 119, 120, 300, SCAN_FRAMES] {
            assert_eq!(
                state.step(started + elapsed, started, &empty, "Lilly", "Beto"),
                TrainerNameStep::Wait,
                "elapsed {elapsed}"
            );
        }
        assert_eq!(
            state.step(started + SCAN_FRAMES + 1, started, &empty, "Lilly", "Beto"),
            TrainerNameStep::KeepOriginal
        );
        assert_eq!(
            state.step(started + SCAN_FRAMES + 2, started, &empty, "Lilly", "Beto"),
            TrainerNameStep::Wait,
            "the keep-original report happens once"
        );
        // Two copies are ambiguous: no write, the ROM name stays.
        let mut two = trainer_ram(TRAINER_BASE, "Lilly");
        put_trainer_name(&mut two, 0x0214_1120, "Lilly");
        put_player_info_sig(&mut two, 0x0214_1120);
        let mut state = TradeTrainerName::default();
        assert_eq!(
            state.step(started + 120, started, &two, "Lilly", "Beto"),
            TrainerNameStep::Wait
        );
        assert_eq!(
            state.step(started + SCAN_FRAMES + 1, started, &two, "Lilly", "Beto"),
            TrainerNameStep::KeepOriginal
        );
    }
}
