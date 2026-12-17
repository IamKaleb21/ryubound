//! The pure app<->app trade protocol: two players agree on a one-for-one party trade, exchange each
//! slot's raw encrypted 220-byte record, journal `prepared`, and commit with a `status` handshake
//! before either side may write. No I/O and no clock reads: every method takes the current time in
//! as a [`Duration`] and returns the effects to perform.

use std::collections::HashSet;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use super::validate;

/// Bytes in one raw encrypted party slot.
pub const SLOT_LEN: usize = 220;
/// Party slots in one game (0-5).
pub const SLOT_COUNT: usize = 6;
/// How often an unacknowledged outgoing message is sent again.
pub const RESEND_EVERY: Duration = Duration::from_secs(2);
/// How long a trade may go without progress while negotiating before it fails.
pub const GIVE_UP_AFTER: Duration = Duration::from_secs(30);
/// How long an offer waits for the friend to pick a Pokémon (they may still be walking to the
/// ghost or in a menu); matches the in-game bridge's wait (`shared::ingame::WAIT_TIMEOUT_FRAMES`).
pub const PICK_WINDOW: Duration = Duration::from_secs(120);
/// The refusal reason sent when the Pokémon to receive is already in this side's party.
pub const REFUSAL_DUPLICATE: &str = "duplicate";

/// Which side of the trade this app is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Proposer,
    Partner,
}

/// The page's trade phases, exactly as contract v2 / L8 names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Offered,
    Answered,
    Confirmed,
    Written,
    Saved,
    Declined,
    Cancelled,
    Failed,
}

/// A party Pokémon as a trade carries it: the page's `<mon>` object (`me.party` entry plus `slot`),
/// its PID, and (once known) its raw encrypted slot.
#[derive(Clone, Debug, PartialEq)]
pub struct Mon {
    pub slot: u8,
    pub pid: u32,
    pub json: Value,
    pub bytes: Option<[u8; SLOT_LEN]>,
}

/// One trade as the page sees it. `give` and `get` are viewer-relative (L9): the Pokémon this
/// player gives and the one this player receives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TradeView {
    pub id: String,
    pub role: Role,
    pub partner: String,
    pub phase: Phase,
    pub give: Option<Value>,
    pub get: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Optional provenance: `"game"` for a trade started from the field by talking to a ghost;
    /// absent for a Binder trade (the L8 contract's optional field).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

impl Role {
    /// `"proposer"` or `"partner"`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Proposer => "proposer",
            Role::Partner => "partner",
        }
    }
}

impl TradeView {
    /// The page object as JSON: `{id, role, partner, phase, give, get[, error]}`.
    pub fn json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// A page action queued for the emulator thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Offer { id: String, to: String, slot: u8 },
    Answer { id: String, slot: Option<u8> },
    Confirm { id: String },
    Cancel { id: String },
}

/// What the engine asks the runtime to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Publish `{"type":"trade","trade":view}` to the page.
    Page(TradeView),
    /// Send `{"type":"to","player":to,"body":body}` to the relay.
    Relay { to: String, body: Value },
    /// Journal this trade as `prepared` durably, then call `Engine::prepared` to send the ack.
    Prepare(Box<WriteJob>),
    /// Journal this trade as `committed` durably, then call `Engine::journal_committed`.
    Commit(String),
    /// Journal this trade as `aborted` durably (creating the entry from `job` when no journal
    /// record exists yet), then call `Engine::journal_aborted`.
    Abort {
        id: String,
        job: Option<Box<WriteJob>>,
    },
}

/// Everything the executor needs to write one confirmed trade.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteJob {
    pub id: String,
    pub partner: String,
    pub slot: u8,
    pub given_pid: u32,
    pub given_bytes: [u8; SLOT_LEN],
    pub received_pid: u32,
    pub received_bytes: [u8; SLOT_LEN],
    pub received_slot: u8,
    pub role: Role,
}

/// The journal state a recovered or answered trade reports for the status protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalState {
    Prepared,
    Committed,
    Aborted,
}

/// One journaled trade as the engine needs it to answer `status`/`data`/`ack` after a restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalNote {
    pub id: String,
    pub partner: String,
    pub state: JournalState,
    pub received_hex: String,
    /// The Pokémon this side gives in that trade: reserved until the trade is settled.
    pub given_pid: u32,
    /// Saved or aborted: the entry no longer reserves anything.
    pub settled: bool,
}

#[derive(Clone, Debug)]
struct Pending {
    kind: &'static str,
    body: Value,
    last_sent: Duration,
}

#[derive(Clone, Debug)]
struct Trade {
    id: String,
    role: Role,
    partner: String,
    phase: Phase,
    give: Option<Mon>,
    get: Option<Mon>,
    error: Option<String>,
    via: Option<String>,
    seen: HashSet<String>,
    pending: Vec<Pending>,
    last_progress: Duration,
    confirm_sent: bool,
    confirm_received: bool,
    own_data_acked: bool,
    own_prepared: bool,
    own_committed: bool,
    own_aborted: bool,
    commit_pending: bool,
    abort_pending: bool,
    last_status: Option<Duration>,
    /// Why this side refused, told to the partner in an `aborted` status answer.
    refusal: Option<&'static str>,
    /// The reason the partner gave in its `aborted` status answer.
    peer_refusal: Option<String>,
}

impl Trade {
    fn view(&self) -> TradeView {
        TradeView {
            id: self.id.clone(),
            role: self.role,
            partner: self.partner.clone(),
            phase: self.phase,
            give: self.give.as_ref().map(|mon| mon.json.clone()),
            get: self.get.as_ref().map(|mon| mon.json.clone()),
            error: self.error.clone(),
            via: self.via.clone(),
        }
    }

    fn page(&self, effects: &mut Vec<Effect>) {
        effects.push(Effect::Page(self.view()));
    }

    /// Queue a message to the peer and send it now.
    fn send(&mut self, kind: &'static str, body: Value, now: Duration, effects: &mut Vec<Effect>) {
        effects.push(Effect::Relay {
            to: self.partner.clone(),
            body: json!({ "trade": body }),
        });
        self.pending.push(Pending {
            kind,
            body,
            last_sent: now,
        });
    }

    fn clear_pending(&mut self) {
        self.pending.clear();
    }

    fn ack(&self, of: &str) -> Effect {
        Effect::Relay {
            to: self.partner.clone(),
            body: json!({ "trade": { "kind": "ack", "id": self.id, "of": of } }),
        }
    }
}

#[derive(Clone, Debug)]
struct Recovered {
    note: JournalNote,
    pending_effect: bool,
    last_status: Option<Duration>,
}

fn status_answer_effect(to: &str, id: &str, state: &str) -> Effect {
    refusal_answer_effect(to, id, state, None)
}

/// A status answer that also tells the partner why this side refused, when it knows.
fn refusal_answer_effect(to: &str, id: &str, state: &str, reason: Option<&str>) -> Effect {
    let mut trade = json!({ "kind": "status", "id": id, "state": state });
    if let Some(reason) = reason {
        trade["reason"] = json!(reason);
    }
    Effect::Relay {
        to: to.to_string(),
        body: json!({ "trade": trade }),
    }
}

fn status_request_effect(to: &str, id: &str) -> Effect {
    Effect::Relay {
        to: to.to_string(),
        body: json!({ "trade": { "kind": "status", "id": id } }),
    }
}

/// The pure trade state machine.
pub struct Engine {
    /// `party5` tables (`{"sp5": ...}`) used to validate received records; `None` for retail
    /// numbers only (the tests' small records).
    tables: Option<Value>,
    trades: Vec<Trade>,
    /// PIDs currently in this player's party, for refusing a received record already held.
    party_pids: Vec<u32>,
    /// Trade ids already in the journal (or terminal); a replayed offer never enters as new.
    journaled: HashSet<String>,
    /// Journaled trades from this or an earlier session, for status/data/ack answers and the
    /// in-doubt status poll.
    recovered: Vec<Recovered>,
}

/// Build a `data` message body.
fn data_body(id: &str, bytes: &[u8; SLOT_LEN]) -> Value {
    json!({
        "kind": "data",
        "id": id,
        "bytes": super::hex_encode(bytes),
    })
}

/// A peer's `<mon>` object plus its announced PID, as a [`Mon`] (no raw bytes yet).
fn peer_mon(json: &Value, pid: u32) -> Option<Mon> {
    let slot = json.get("slot")?.as_u64()?;
    if slot >= SLOT_COUNT as u64 {
        return None;
    }
    if let Some(key) = json.get("key").and_then(Value::as_str)
        && let Some(head) = key.split('-').next()
        && let Ok(key_pid) = u32::from_str_radix(head, 16)
        && key_pid != pid
    {
        return None;
    }
    Some(Mon {
        slot: u8::try_from(slot).ok()?,
        pid,
        json: json.clone(),
        bytes: None,
    })
}

/// Move a trade to `failed` with an error, stop all outgoing messages, and tell the page.
fn fail_trade(trade: &mut Trade, error: String, now: Duration, effects: &mut Vec<Effect>) {
    trade.phase = Phase::Failed;
    trade.error = Some(error);
    trade.clear_pending();
    trade.last_progress = now;
    trade.page(effects);
}

/// The prepared/write job of a trade whose both raw slots are present.
fn write_job(trade: &Trade) -> Option<WriteJob> {
    let give = trade.give.as_ref()?;
    let get = trade.get.as_ref()?;
    Some(WriteJob {
        id: trade.id.clone(),
        partner: trade.partner.clone(),
        slot: give.slot,
        given_pid: give.pid,
        given_bytes: give.bytes?,
        received_pid: get.pid,
        received_bytes: get.bytes?,
        received_slot: get.slot,
        role: trade.role,
    })
}

/// Enter `confirmed` once this side has the peer's bytes, the peer acknowledged this side's bytes,
/// and the confirmation step happened.
fn check_confirmed(trade: &mut Trade, now: Duration, effects: &mut Vec<Effect>) {
    if trade.phase != Phase::Answered {
        return;
    }
    let Some(give) = &trade.give else { return };
    let Some(get) = &trade.get else { return };
    if give.bytes.is_none() || get.bytes.is_none() || !trade.own_prepared || !trade.own_committed {
        return;
    }
    if matches!(trade.role, Role::Proposer) && !trade.confirm_sent {
        return;
    }
    if matches!(trade.role, Role::Partner) && !trade.confirm_received {
        return;
    }
    trade.phase = Phase::Confirmed;
    trade.clear_pending();
    trade.last_progress = now;
    trade.page(effects);
}

impl Engine {
    /// Start an engine. `tables` is the hack's species table wrapped as `party5` expects
    /// (`{"sp5": ...}`) or `None`.
    pub fn new(tables: Option<Value>) -> Engine {
        Engine {
            tables,
            trades: Vec::new(),
            party_pids: Vec::new(),
            journaled: HashSet::new(),
            recovered: Vec::new(),
        }
    }

    /// Load journaled trades for status/data/ack answers and in-doubt polling.
    pub fn seed_journal(&mut self, notes: impl IntoIterator<Item = JournalNote>) {
        for note in notes {
            self.journaled.insert(note.id.clone());
            if !self.recovered.iter().any(|recovered| recovered.note.id == note.id) {
                self.recovered.push(Recovered {
                    note,
                    pending_effect: false,
                    last_status: None,
                });
            }
        }
    }

    /// Tell the engine which PIDs are in the party right now.
    pub fn set_party_pids(&mut self, pids: &[u32]) {
        self.party_pids = pids.to_vec();
    }

    /// Remember ids already journaled, so a replayed message never enters as a new trade.
    pub fn note_journaled(&mut self, ids: impl IntoIterator<Item = String>) {
        self.journaled.extend(ids);
    }

    /// Whether this id is an active trade in the engine.
    #[must_use]
    pub fn has_trade(&self, id: &str) -> bool {
        self.trades.iter().any(|trade| trade.id == id)
    }

    /// A prepared trade still waiting for the protocol's partner ack/confirmation: enforcement must
    /// leave its slot alone until the engine writes it.
    #[must_use]
    pub fn awaiting_protocol_write(&self, id: &str) -> bool {
        self.trades.iter().any(|trade| {
            trade.id == id
                && trade.own_prepared
                && matches!(trade.phase, Phase::Answered | Phase::Confirmed)
        })
    }

    fn reservation_conflict(&self, exclude: Option<&str>, slot: u8, pid: u32) -> bool {
        // A journaled trade that is not saved or aborted still owes its Pokémon, also after a
        // restart, when it is no longer a live trade (slots move between sessions; the PID does not).
        let journaled = self.recovered.iter().any(|recovered| {
            exclude != Some(recovered.note.id.as_str())
                && !recovered.note.settled
                && recovered.note.given_pid == pid
        });
        journaled || self.trades.iter().any(|trade| {
            exclude != Some(trade.id.as_str())
                && matches!(trade.phase, Phase::Offered | Phase::Answered | Phase::Confirmed)
                && trade
                    .give
                    .as_ref()
                    .is_some_and(|give| give.slot == slot || give.pid == pid)
        })
    }

    /// Create a proposer trade for the Pokémon `give`, offering it to `to`.
    pub fn offer(
        &mut self,
        id: String,
        to: String,
        give: Mon,
        now: Duration,
    ) -> Result<Vec<Effect>, String> {
        self.offer_with_via(id, to, give, None, now)
    }

    /// Create a proposer trade started by the in-game flow (the page shows `via: "game"`).
    pub fn offer_game(
        &mut self,
        id: String,
        to: String,
        give: Mon,
        now: Duration,
    ) -> Result<Vec<Effect>, String> {
        self.offer_with_via(id, to, give, Some("game".to_string()), now)
    }

    fn offer_with_via(
        &mut self,
        id: String,
        to: String,
        give: Mon,
        via: Option<String>,
        now: Duration,
    ) -> Result<Vec<Effect>, String> {
        if self.trades.iter().any(|t| t.id == id) || self.journaled.contains(&id) {
            return Err(format!("a trade with id {id} already exists"));
        }
        if self.reservation_conflict(None, give.slot, give.pid) {
            return Err("that Pokémon is already in another open trade".to_string());
        }
        let mut effects = Vec::new();
        let mut trade = Trade {
            id: id.clone(),
            role: Role::Proposer,
            partner: to,
            phase: Phase::Offered,
            give: Some(give.clone()),
            get: None,
            error: None,
            via: via.clone(),
            seen: HashSet::new(),
            pending: Vec::new(),
            last_progress: now,
            confirm_sent: false,
            confirm_received: false,
            own_data_acked: false,
            own_prepared: false,
            own_committed: false,
            own_aborted: false,
            commit_pending: false,
            abort_pending: false,
            last_status: None,
            refusal: None,
            peer_refusal: None,
        };
        let mut body = json!({
            "kind": "offer",
            "id": id,
            "give": give.json,
            "pid": give.pid,
        });
        if let Some(via) = &via {
            body["via"] = json!(via);
        }
        trade.send("offer", body, now, &mut effects);
        trade.page(&mut effects);
        self.trades.push(trade);
        Ok(effects)
    }

    /// The partner accepts, giving `give` back.
    pub fn answer(&mut self, id: &str, give: Mon, now: Duration) -> Result<Vec<Effect>, String> {
        let Some(existing) = self.trades.iter().find(|t| t.id == id) else {
            return Err(format!("no trade with id {id}"));
        };
        if existing.role != Role::Partner || existing.phase != Phase::Offered {
            return Err("this trade is not awaiting an answer".to_string());
        }
        if self.reservation_conflict(Some(id), give.slot, give.pid) {
            return Err("that Pokémon is already in another open trade".to_string());
        }
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Err(format!("no trade with id {id}"));
        };
        let mut effects = Vec::new();
        trade.give = Some(give.clone());
        trade.phase = Phase::Answered;
        trade.last_progress = now;
        trade.clear_pending();
        let answer = json!({
            "kind": "answer",
            "id": id,
            "give": give.json,
            "pid": give.pid,
        });
        trade.send("answer", answer, now, &mut effects);
        trade.page(&mut effects);
        Ok(effects)
    }

    /// The partner declines.
    pub fn decline(&mut self, id: &str, now: Duration) -> Result<Vec<Effect>, String> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Err(format!("no trade with id {id}"));
        };
        if trade.role != Role::Partner || trade.phase != Phase::Offered {
            return Err("this trade is not awaiting an answer".to_string());
        }
        let mut effects = Vec::new();
        trade.phase = Phase::Declined;
        trade.last_progress = now;
        trade.clear_pending();
        trade.send(
            "answer",
            json!({ "kind": "answer", "id": id, "decline": true }),
            now,
            &mut effects,
        );
        trade.page(&mut effects);
        Ok(effects)
    }

    /// The proposer confirms the answer (and sends its data).
    pub fn confirm(&mut self, id: &str, now: Duration) -> Result<Vec<Effect>, String> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Err(format!("no trade with id {id}"));
        };
        if trade.role != Role::Proposer || trade.phase != Phase::Answered {
            return Err("this trade is not awaiting confirmation".to_string());
        }
        let Some(bytes) = trade.give.as_ref().and_then(|mon| mon.bytes) else {
            return Err("the offered Pokémon has no slot bytes".to_string());
        };
        let mut effects = Vec::new();
        trade.confirm_sent = true;
        trade.last_progress = now;
        trade.clear_pending();
        trade.send(
            "confirm",
            json!({ "kind": "confirm", "id": id }),
            now,
            &mut effects,
        );
        trade.send("data", data_body(id, &bytes), now, &mut effects);
        check_confirmed(trade, now, &mut effects);
        Ok(effects)
    }

    /// The page cancels a trade.
    pub fn cancel(&mut self, id: &str, now: Duration) -> Result<Vec<Effect>, String> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Err(format!("no trade with id {id}"));
        };
        if trade.own_prepared
            || trade.own_data_acked
            || matches!(
                trade.phase,
                Phase::Confirmed | Phase::Written | Phase::Saved
            )
        {
            return Err("the trade is already prepared and cannot be cancelled".to_string());
        }
        if !matches!(trade.phase, Phase::Offered | Phase::Answered) {
            return Err("this trade has already ended".to_string());
        }
        let mut effects = Vec::new();
        trade.phase = Phase::Cancelled;
        trade.last_progress = now;
        trade.clear_pending();
        trade.send(
            "cancel",
            json!({ "kind": "cancel", "id": id }),
            now,
            &mut effects,
        );
        trade.page(&mut effects);
        Ok(effects)
    }

    /// Fail a trade with an error shown on the page.
    pub fn fail(&mut self, id: &str, error: String, now: Duration) -> Vec<Effect> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        if !matches!(
            trade.phase,
            Phase::Offered | Phase::Answered | Phase::Confirmed
        ) {
            return Vec::new();
        }
        let mut effects = Vec::new();
        fail_trade(trade, error, now, &mut effects);
        effects
    }

    /// Handle one relay `from` body (`{"trade":{...}}`) from `from`.
    pub fn receive(&mut self, from: &str, body: &Value, now: Duration) -> Vec<Effect> {
        let Some(obj) = body.get("trade").and_then(Value::as_object) else {
            return Vec::new();
        };
        let Some(kind) = obj.get("kind").and_then(Value::as_str) else {
            return Vec::new();
        };
        let Some(id) = obj.get("id").and_then(Value::as_str) else {
            return Vec::new();
        };
        if kind == "status" {
            return match obj.get("state").and_then(Value::as_str) {
                Some(state) => {
                    let reason = obj.get("reason").and_then(Value::as_str);
                    self.receive_status_answer(from, id, state, reason, now)
                }
                None => self.receive_status_request(from, id, now),
            };
        }
        if kind == "ack" {
            let of = obj.get("of").and_then(Value::as_str);
            if self.trades.iter().any(|t| t.id == id) {
                return self.receive_ack(from, id, of, now);
            }
            if let Some(rec) = self.recovered.iter_mut().find(|r| r.note.id == id) {
                if from != rec.note.partner {
                    return Vec::new();
                }
                if of == Some("data")
                    && rec.note.state == JournalState::Prepared
                    && !rec.pending_effect
                {
                    rec.pending_effect = true;
                    return vec![Effect::Commit(id.to_string())];
                }
            }
            return Vec::new();
        }
        if kind == "data" && !self.trades.iter().any(|t| t.id == id) {
            return self.receive_recovered_data(from, id, obj);
        }

        if let Some(index) = self.trades.iter().position(|t| t.id == id) {
            let trade = &self.trades[index];
            if from != trade.partner {
                return Vec::new();
            }
            if trade.phase == Phase::Failed {
                if kind == "data" && trade.own_aborted {
                    return vec![refusal_answer_effect(from, id, "aborted", trade.refusal)];
                }
                return Vec::new();
            }
            if trade.seen.contains(kind) {
                // Idempotent: the transition already ran; acknowledge again so the peer stops
                // resending.
                return vec![trade.ack(kind)];
            }
        }

        if !self.trades.iter().any(|t| t.id == id)
            && (self.journaled.contains(id) || kind != "offer")
        {
            return Vec::new();
        }

        match kind {
            "offer" => self.receive_offer(from, id, obj, now),
            "answer" => self.receive_answer(from, id, obj, now),
            "confirm" => self.receive_confirm(from, id, now),
            "data" => self.receive_data(from, id, obj, now),
            "done" => self.receive_done(from, id, now),
            "cancel" => self.receive_cancel(from, id, now),
            _ => Vec::new(),
        }
    }

    fn receive_status_request(&mut self, from: &str, id: &str, now: Duration) -> Vec<Effect> {
        if let Some(index) = self.trades.iter().position(|t| t.id == id) {
            if from != self.trades[index].partner {
                return Vec::new();
            }
            let state = if self.trades[index].own_committed
                || matches!(
                    self.trades[index].phase,
                    Phase::Confirmed | Phase::Written | Phase::Saved
                )
            {
                "committed"
            } else if self.trades[index].own_prepared && !self.trades[index].own_aborted {
                "prepared"
            } else if matches!(
                self.trades[index].phase,
                Phase::Failed | Phase::Cancelled | Phase::Declined
            ) || self.trades[index].own_aborted
            {
                "aborted"
            } else {
                // The id is ours but never prepared: abort it locally and answer unknown.
                let mut effects = Vec::new();
                let trade = &mut self.trades[index];
                if let Some(job) = write_job(trade) {
                    effects.push(Effect::Abort {
                        id: id.to_string(),
                        job: Some(Box::new(job)),
                    });
                }
                fail_trade(
                    trade,
                    "the partner checked the trade before it was prepared".to_string(),
                    now,
                    &mut effects,
                );
                effects.push(status_answer_effect(from, id, "unknown"));
                return effects;
            };
            let reason = if state == "aborted" { self.trades[index].refusal } else { None };
            return vec![refusal_answer_effect(from, id, state, reason)];
        }
        if let Some(rec) = self.recovered.iter().find(|r| r.note.id == id) {
            if from != rec.note.partner {
                return Vec::new();
            }
            let state = match rec.note.state {
                JournalState::Prepared => "prepared",
                JournalState::Committed => "committed",
                JournalState::Aborted => "aborted",
            };
            return vec![status_answer_effect(from, id, state)];
        }
        vec![status_answer_effect(from, id, "unknown")]
    }

    fn receive_status_answer(
        &mut self,
        from: &str,
        id: &str,
        state: &str,
        reason: Option<&str>,
        now: Duration,
    ) -> Vec<Effect> {
        if let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) {
            if from != trade.partner {
                return Vec::new();
            }
            if state == "aborted" && reason.is_some() && trade.peer_refusal.is_none() {
                trade.peer_refusal = reason.map(str::to_string);
            }
            if !trade.own_prepared
                || trade.own_committed
                || trade.own_aborted
                || trade.commit_pending
                || trade.abort_pending
            {
                return Vec::new();
            }
            return match state {
                "prepared" | "committed" => {
                    trade.commit_pending = true;
                    trade.last_progress = now;
                    vec![Effect::Commit(id.to_string())]
                }
                "aborted" | "unknown" => {
                    trade.abort_pending = true;
                    vec![Effect::Abort {
                        id: id.to_string(),
                        job: None,
                    }]
                }
                _ => Vec::new(),
            };
        }
        if let Some(rec) = self.recovered.iter_mut().find(|r| r.note.id == id) {
            if from != rec.note.partner
                || rec.note.state != JournalState::Prepared
                || rec.pending_effect
            {
                return Vec::new();
            }
            return match state {
                "prepared" | "committed" => {
                    rec.pending_effect = true;
                    vec![Effect::Commit(id.to_string())]
                }
                "aborted" | "unknown" => {
                    rec.pending_effect = true;
                    vec![Effect::Abort {
                        id: id.to_string(),
                        job: None,
                    }]
                }
                _ => Vec::new(),
            };
        }
        Vec::new()
    }

    fn receive_recovered_data(
        &mut self,
        from: &str,
        id: &str,
        obj: &serde_json::Map<String, Value>,
    ) -> Vec<Effect> {
        let Some(rec) = self.recovered.iter().find(|r| r.note.id == id) else {
            return Vec::new();
        };
        if from != rec.note.partner {
            return Vec::new();
        }
        match rec.note.state {
            JournalState::Prepared | JournalState::Committed => {
                let same = obj.get("bytes").and_then(Value::as_str)
                    == Some(rec.note.received_hex.as_str());
                if same {
                    vec![Effect::Relay {
                        to: from.to_string(),
                        body: json!({ "trade": { "kind": "ack", "id": id, "of": "data" } }),
                    }]
                } else {
                    Vec::new()
                }
            }
            JournalState::Aborted => vec![status_answer_effect(from, id, "aborted")],
        }
    }

    fn receive_offer(
        &mut self,
        from: &str,
        id: &str,
        obj: &serde_json::Map<String, Value>,
        now: Duration,
    ) -> Vec<Effect> {
        if self.trades.iter().any(|t| t.id == id) || self.journaled.contains(id) {
            return Vec::new();
        }
        let Some(pid) = obj
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
        else {
            return Vec::new();
        };
        let Some(give_json) = obj.get("give") else {
            return Vec::new();
        };
        let Some(get) = peer_mon(give_json, pid) else {
            return Vec::new();
        };
        let via = obj
            .get("via")
            .and_then(Value::as_str)
            .filter(|via| *via == "game")
            .map(str::to_string);
        let trade = Trade {
            id: id.to_string(),
            role: Role::Partner,
            partner: from.to_string(),
            phase: Phase::Offered,
            give: None,
            get: Some(get),
            error: None,
            via,
            seen: HashSet::from(["offer".to_string()]),
            pending: Vec::new(),
            last_progress: now,
            confirm_sent: false,
            confirm_received: false,
            own_data_acked: false,
            own_prepared: false,
            own_committed: false,
            own_aborted: false,
            commit_pending: false,
            abort_pending: false,
            last_status: None,
            refusal: None,
            peer_refusal: None,
        };
        let mut effects = vec![trade.ack("offer")];
        trade.page(&mut effects);
        self.trades.push(trade);
        effects
    }

    fn receive_answer(
        &mut self,
        from: &str,
        id: &str,
        obj: &serde_json::Map<String, Value>,
        now: Duration,
    ) -> Vec<Effect> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        if trade.role != Role::Proposer || trade.phase != Phase::Offered || from != trade.partner {
            return Vec::new();
        }
        let decline = obj
            .get("decline")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if decline {
            trade.seen.insert("answer".to_string());
            trade.phase = Phase::Declined;
            trade.last_progress = now;
            trade.clear_pending();
            let mut effects = vec![trade.ack("answer")];
            trade.page(&mut effects);
            return effects;
        }
        let Some(pid) = obj
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
        else {
            return Vec::new();
        };
        let Some(give_json) = obj.get("give") else {
            return Vec::new();
        };
        let Some(mon) = peer_mon(give_json, pid) else {
            return Vec::new();
        };
        trade.seen.insert("answer".to_string());
        trade.get = Some(mon);
        trade.phase = Phase::Answered;
        trade.last_progress = now;
        trade.clear_pending();
        let mut effects = vec![trade.ack("answer")];
        trade.page(&mut effects);
        effects
    }

    fn receive_confirm(&mut self, from: &str, id: &str, now: Duration) -> Vec<Effect> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        if trade.role != Role::Partner || trade.phase != Phase::Answered || from != trade.partner {
            return Vec::new();
        }
        trade.seen.insert("confirm".to_string());
        trade.confirm_received = true;
        trade.last_progress = now;
        trade.clear_pending();
        let mut effects = vec![trade.ack("confirm")];
        if let Some(bytes) = trade.give.as_ref().and_then(|mon| mon.bytes) {
            let body = data_body(id, &bytes);
            trade.send("data", body, now, &mut effects);
        }
        check_confirmed(trade, now, &mut effects);
        effects
    }

    fn receive_data(
        &mut self,
        from: &str,
        id: &str,
        obj: &serde_json::Map<String, Value>,
        now: Duration,
    ) -> Vec<Effect> {
        let tables = self.tables.clone();
        let party_pids = self.party_pids.clone();
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        if from != trade.partner || !matches!(trade.phase, Phase::Answered | Phase::Confirmed) {
            return Vec::new();
        }
        let Some(get) = trade.get.as_ref() else {
            return Vec::new();
        };
        let announced_pid = get.pid;
        let Some(hex) = obj.get("bytes").and_then(Value::as_str) else {
            let mut effects = Vec::new();
            fail_trade(trade, "the received data message has no bytes".to_string(), now, &mut effects);
            return effects;
        };
        let bytes = match super::slot_from_hex(hex) {
            Ok(bytes) => bytes,
            Err(err) => {
                let mut effects = Vec::new();
                fail_trade(trade, format!("the received data is not a party slot: {err}"), now, &mut effects);
                return effects;
            }
        };
        if let Err(err) = validate::validate_received(&bytes, announced_pid, tables.as_ref()) {
            let mut effects = Vec::new();
            fail_trade(trade, format!("the received Pokémon is not usable: {err}"), now, &mut effects);
            return effects;
        }
        if party_pids.contains(&announced_pid) {
            let mut effects = Vec::new();
            trade.refusal = Some(REFUSAL_DUPLICATE);
            fail_trade(
                trade,
                "the Pokémon to receive is already in your party".to_string(),
                now,
                &mut effects,
            );
            return effects;
        }
        trade.seen.insert("data".to_string());
        if let Some(get) = trade.get.as_mut() {
            get.bytes = Some(bytes);
        }
        trade.last_progress = now;
        match write_job(trade) {
            Some(job) => vec![Effect::Prepare(Box::new(job))],
            None => {
                let mut effects = Vec::new();
                fail_trade(trade, "the trade has no raw slot bytes to prepare".to_string(), now, &mut effects);
                effects
            }
        }
    }

    /// The runtime durably journaled this trade as `prepared`: send the data ack now and wait for
    /// the partner's ack of our data (or a status answer) before committing.
    pub fn prepared(&mut self, id: &str, now: Duration) -> Vec<Effect> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        if matches!(
            trade.phase,
            Phase::Declined | Phase::Cancelled | Phase::Failed | Phase::Saved
        ) {
            return Vec::new();
        }
        if trade.get.as_ref().and_then(|mon| mon.bytes).is_none() {
            return Vec::new();
        }
        trade.own_prepared = true;
        trade.last_progress = now;
        let mut effects = vec![trade.ack("data")];
        if trade.own_data_acked {
            if !trade.own_committed && !trade.commit_pending {
                trade.commit_pending = true;
                effects.push(Effect::Commit(id.to_string()));
            }
        } else {
            trade.error = Some(format!(
                "Waiting for {} to finish the trade",
                trade.partner
            ));
            trade.last_status = Some(now);
            trade.page(&mut effects);
        }
        self.journaled.insert(id.to_string());
        effects
    }

    /// The runtime durably journaled this trade as `committed`: it may now be written.
    pub fn journal_committed(&mut self, id: &str, now: Duration) -> Vec<Effect> {
        let mut effects = Vec::new();
        if let Some(trade) = self.trades.iter_mut().find(|t| t.id == id)
            && trade.own_prepared
            && !trade.own_committed
        {
            trade.own_committed = true;
            trade.own_data_acked = true;
            trade.commit_pending = false;
            trade.error = None;
            trade.last_progress = now;
            check_confirmed(trade, now, &mut effects);
        }
        if let Some(rec) = self.recovered.iter_mut().find(|r| r.note.id == id) {
            rec.note.state = JournalState::Committed;
            rec.pending_effect = false;
        }
        self.journaled.insert(id.to_string());
        effects
    }

    /// The runtime durably journaled this trade as `aborted`.
    pub fn journal_aborted(&mut self, id: &str, now: Duration) -> Vec<Effect> {
        let mut effects = Vec::new();
        if let Some(trade) = self.trades.iter_mut().find(|t| t.id == id)
            && !matches!(trade.phase, Phase::Written | Phase::Saved)
        {
            trade.own_aborted = true;
            trade.abort_pending = false;
            let error = match trade.peer_refusal.as_deref() {
                Some(REFUSAL_DUPLICATE) => format!(
                    "{} already has the Pokémon you offered in their party",
                    trade.partner
                ),
                _ => "the partner did not prepare the trade".to_string(),
            };
            fail_trade(trade, error, now, &mut effects);
        }
        if let Some(rec) = self.recovered.iter_mut().find(|r| r.note.id == id) {
            rec.note.state = JournalState::Aborted;
            rec.pending_effect = false;
        }
        effects
    }

    /// Surface a non-terminal error text on an active trade (duplicate received PID at write time).
    pub fn block(&mut self, id: &str, error: String, now: Duration) -> Vec<Effect> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        if matches!(
            trade.phase,
            Phase::Written | Phase::Saved | Phase::Failed | Phase::Cancelled | Phase::Declined
        ) {
            return Vec::new();
        }
        if trade.error.as_deref() == Some(error.as_str()) {
            return Vec::new();
        }
        trade.error = Some(error);
        trade.last_progress = now;
        let mut effects = Vec::new();
        trade.page(&mut effects);
        effects
    }

    fn receive_done(&mut self, from: &str, id: &str, now: Duration) -> Vec<Effect> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        if from != trade.partner {
            return Vec::new();
        }
        trade.seen.insert("done".to_string());
        trade.last_progress = now;
        vec![trade.ack("done")]
    }

    fn receive_cancel(&mut self, from: &str, id: &str, now: Duration) -> Vec<Effect> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        if from != trade.partner {
            return Vec::new();
        }
        trade.seen.insert("cancel".to_string());
        let mut effects = vec![trade.ack("cancel")];
        if matches!(trade.phase, Phase::Offered | Phase::Answered)
            && !trade.own_prepared
            && !trade.own_data_acked
        {
            trade.phase = Phase::Cancelled;
            trade.last_progress = now;
            trade.clear_pending();
            trade.page(&mut effects);
        }
        effects
    }

    fn receive_ack(
        &mut self,
        from: &str,
        id: &str,
        of: Option<&str>,
        now: Duration,
    ) -> Vec<Effect> {
        let Some(of) = of else {
            return Vec::new();
        };
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        if from != trade.partner || trade.phase == Phase::Failed {
            return Vec::new();
        }
        trade.pending.retain(|pending| pending.kind != of);
        trade.last_progress = now;
        if of != "data" {
            return Vec::new();
        }
        if !trade.own_prepared {
            // The partner prepared and acked our data before we prepared: remember it; preparing
            // will emit the durable commit right after our prepared record.
            trade.own_data_acked = true;
            return Vec::new();
        }
        if !trade.own_committed && !trade.commit_pending {
            trade.commit_pending = true;
            return vec![Effect::Commit(id.to_string())];
        }
        Vec::new()
    }

    /// Resend unacknowledged messages, poll `status` while in doubt, and fail trades that stopped
    /// progressing before preparing.
    pub fn tick(&mut self, now: Duration) -> Vec<Effect> {
        let mut effects = Vec::new();
        for trade in &mut self.trades {
            let idle = now.saturating_sub(trade.last_progress);
            let stalled = idle >= GIVE_UP_AFTER;
            let limit = if trade.phase == Phase::Offered { PICK_WINDOW } else { GIVE_UP_AFTER };
            if idle >= limit
                && matches!(trade.phase, Phase::Offered | Phase::Answered)
                && !trade.own_prepared
                && !trade.own_data_acked
            {
                fail_trade(trade, "the trade timed out".to_string(), now, &mut effects);
                continue;
            }
            if stalled
                && matches!(
                    trade.phase,
                    Phase::Declined | Phase::Cancelled | Phase::Failed | Phase::Written | Phase::Saved
                )
            {
                trade.clear_pending();
            }
            // In doubt: prepared, neither committed nor aborted, nothing pending.
            if trade.own_prepared
                && !trade.own_committed
                && !trade.own_aborted
                && !trade.commit_pending
                && !trade.abort_pending
            {
                let due = trade
                    .last_status
                    .is_none_or(|last| now.saturating_sub(last) >= RESEND_EVERY);
                if due {
                    trade.last_status = Some(now);
                    effects.push(status_request_effect(&trade.partner, &trade.id));
                }
                // Data was exchanged: whatever the last message said, the trade is past `answered`
                // (no Confirm button) and waits for the partner.
                let moved = trade.phase == Phase::Answered;
                if moved {
                    trade.phase = Phase::Confirmed;
                }
                let waiting = format!("Waiting for {} to finish the trade", trade.partner);
                if moved || trade.error.as_deref() != Some(waiting.as_str()) {
                    trade.error = Some(waiting);
                    trade.page(&mut effects);
                }
            }
            let partner = trade.partner.clone();
            for pending in &mut trade.pending {
                if now.saturating_sub(pending.last_sent) >= RESEND_EVERY {
                    pending.last_sent = now;
                    effects.push(Effect::Relay {
                        to: partner.clone(),
                        body: json!({ "trade": pending.body }),
                    });
                }
            }
        }
        for rec in &mut self.recovered {
            if rec.note.state != JournalState::Prepared || rec.pending_effect {
                continue;
            }
            let due = rec
                .last_status
                .is_none_or(|last| now.saturating_sub(last) >= RESEND_EVERY);
            if due {
                rec.last_status = Some(now);
                effects.push(status_request_effect(&rec.note.partner, &rec.note.id));
            }
        }
        effects
    }

    /// The verified RAM write happened and the journal says `written`.
    pub fn mark_written(&mut self, id: &str, now: Duration) -> Vec<Effect> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        if trade.phase != Phase::Confirmed {
            return Vec::new();
        }
        trade.phase = Phase::Written;
        trade.error = None;
        trade.last_progress = now;
        trade.clear_pending();
        let mut effects = Vec::new();
        trade.send(
            "done",
            json!({ "kind": "done", "id": id }),
            now,
            &mut effects,
        );
        trade.page(&mut effects);
        effects
    }

    /// The battery save containing the trade reached disk.
    pub fn mark_saved(&mut self, id: &str) -> Vec<Effect> {
        let Some(trade) = self.trades.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        if trade.phase != Phase::Written {
            return Vec::new();
        }
        trade.phase = Phase::Saved;
        let mut effects = Vec::new();
        trade.page(&mut effects);
        effects
    }

    /// Confirmed trades waiting for a safe moment to write.
    pub fn pending_writes(&self) -> Vec<WriteJob> {
        // The visible phase is not the write permission: only a committed trade (the partner
        // acked our data, so it is prepared too) is written; an in-doubt one also shows as confirmed.
        self.trades
            .iter()
            .filter(|trade| {
                trade.phase == Phase::Confirmed && trade.own_committed && !trade.own_aborted
            })
            .filter_map(write_job)
            .collect()
    }

    /// Every trade in the order it first appeared.
    pub fn views(&self) -> Vec<TradeView> {
        self.trades.iter().map(Trade::view).collect()
    }

    /// One trade by id.
    #[allow(dead_code)]
    pub fn view(&self, id: &str) -> Option<TradeView> {
        self.trades.iter().find(|t| t.id == id).map(Trade::view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;
    use crate::trade::identity::SaveIdentity;
    use crate::trade::journal::{Entry, Journal};
    use crate::trade::test_support::{mon, mon_json, slot_bytes};

    fn relays(effects: &[Effect]) -> Vec<(String, Value)> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Relay { to, body } => Some((to.clone(), body.clone())),
                Effect::Page(_) | Effect::Prepare(_) | Effect::Commit(_) | Effect::Abort { .. } => {
                    None
                }
            })
            .collect()
    }

    fn pages(effects: &[Effect]) -> Vec<TradeView> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Page(view) => Some(view.clone()),
                Effect::Relay { .. }
                | Effect::Prepare(_)
                | Effect::Commit(_)
                | Effect::Abort { .. } => None,
            })
            .collect()
    }

    fn message_of(effects: &[Effect], kind: &str) -> Value {
        relays(effects)
            .into_iter()
            .find_map(|(_, body)| {
                let trade = body["trade"].clone();
                (trade["kind"].as_str() == Some(kind)).then_some(body)
            })
            .unwrap_or_else(|| panic!("no relay message of kind {kind} in {effects:?}"))
    }

    fn target_of(effects: &[Effect], kind: &str) -> String {
        relays(effects)
            .into_iter()
            .find_map(|(to, body)| (body["trade"]["kind"].as_str() == Some(kind)).then_some(to))
            .unwrap_or_else(|| panic!("no relay message of kind {kind} in {effects:?}"))
    }

    fn ack_for(effects: &[Effect], of: &str) -> Value {
        relays(effects)
            .into_iter()
            .find_map(|(_, body)| {
                let trade = &body["trade"];
                (trade["kind"].as_str() == Some("ack") && trade["of"].as_str() == Some(of))
                    .then_some(body)
            })
            .unwrap_or_else(|| panic!("no ack of {of} in {effects:?}"))
    }

    fn prepare_of(effects: &[Effect]) -> Option<WriteJob> {
        effects.iter().find_map(|effect| match effect {
            Effect::Prepare(job) => Some((**job).clone()),
            _ => None,
        })
    }

    /// Drive proposer/partner to the point where both data messages are in flight.
    fn to_data_exchange() -> (Engine, Engine, Value, Value) {
        let mut proposer = Engine::new(None);
        let mut partner = Engine::new(None);
        let t0 = Duration::from_millis(0);
        let give_p = mon(0x1111, 0);
        let give_q = mon(0x2222, 2);
        let effects = proposer
            .offer("t1".into(), "ana".into(), give_p, t0)
            .expect("offer");
        let offer = message_of(&effects, "offer");
        partner.receive("bob", &offer, t0);
        let effects = partner.answer("t1", give_q, t0).expect("answer");
        let answer = message_of(&effects, "answer");
        proposer.receive("ana", &answer, t0);
        let effects = proposer.confirm("t1", t0).expect("confirm");
        let confirm = message_of(&effects, "confirm");
        let data_p = message_of(&effects, "data");
        let effects = partner.receive("bob", &confirm, t0);
        let data_q = message_of(&effects, "data");
        (proposer, partner, data_p, data_q)
    }

    fn phase_of(engine: &Engine, id: &str) -> Phase {
        engine.view(id).expect("the trade").phase
    }

    #[test]
    fn the_happy_path_runs_both_roles_to_saved() {
        let mut proposer = Engine::new(None);
        let mut partner = Engine::new(None);
        let t0 = Duration::from_millis(0);
        let t1 = Duration::from_secs(1);
        let t2 = Duration::from_secs(2);
        let t3 = Duration::from_secs(3);
        let give_p = mon(0x1111, 0);
        let give_q = mon(0x2222, 2);

        let effects = proposer
            .offer("t1".into(), "ana".into(), give_p.clone(), t0)
            .expect("offer");
        let view = pages(&effects)[0].clone();
        assert_eq!(view.id, "t1");
        assert_eq!(view.role, Role::Proposer);
        assert_eq!(view.partner, "ana");
        assert_eq!(view.phase, Phase::Offered);
        assert_eq!(view.give, Some(mon_json(0x1111, 0)));
        assert_eq!(view.get, None, "the proposer has nothing from the partner yet");
        assert_eq!(target_of(&effects, "offer"), "ana");
        let offer = message_of(&effects, "offer");
        assert_eq!(offer["trade"]["id"], "t1");
        assert_eq!(offer["trade"]["give"], mon_json(0x1111, 0));
        assert_eq!(offer["trade"]["pid"], 0x1111);

        // The partner sees the offer viewer-relative: give null, get the proposer's mon.
        let effects = partner.receive("bob", &offer, t0);
        let view = pages(&effects)[0].clone();
        assert_eq!(view.role, Role::Partner);
        assert_eq!(view.partner, "bob");
        assert_eq!(view.phase, Phase::Offered);
        assert_eq!(view.give, None, "the partner has not chosen yet");
        assert_eq!(view.get, Some(mon_json(0x1111, 0)));
        assert_eq!(ack_for(&effects, "offer")["trade"]["id"], "t1");

        // Partner answers with its own slot; both sides now have give and get.
        let effects = partner.answer("t1", give_q.clone(), t1).expect("answer");
        let view = pages(&effects)[0].clone();
        assert_eq!(view.phase, Phase::Answered);
        assert_eq!(view.give, Some(mon_json(0x2222, 2)));
        assert_eq!(view.get, Some(mon_json(0x1111, 0)));
        assert_eq!(target_of(&effects, "answer"), "bob");
        let answer = message_of(&effects, "answer");
        assert_eq!(answer["trade"]["give"], mon_json(0x2222, 2));
        assert_eq!(answer["trade"]["pid"], 0x2222);

        let effects = proposer.receive("ana", &answer, t1);
        let view = pages(&effects)[0].clone();
        assert_eq!(view.phase, Phase::Answered);
        assert_eq!(view.give, Some(mon_json(0x1111, 0)));
        assert_eq!(view.get, Some(mon_json(0x2222, 2)));
        assert_eq!(ack_for(&effects, "answer")["trade"]["id"], "t1");

        // Proposer confirms: sends confirm and its own slot's raw bytes.
        let effects = proposer.confirm("t1", t2).expect("confirm");
        let confirm = message_of(&effects, "confirm");
        let data_p = message_of(&effects, "data");
        assert_eq!(data_p["trade"]["bytes"], super::super::hex_encode(&slot_bytes(0x1111, 25)));

        // Partner gets confirm and sends its own data.
        let effects = partner.receive("bob", &confirm, t2);
        assert_eq!(phase_of(&partner, "t1"), Phase::Answered);
        let data_q = message_of(&effects, "data");
        assert_eq!(data_q["trade"]["bytes"], super::super::hex_encode(&slot_bytes(0x2222, 25)));

        // Data crosses both ways; each side journals prepared durably before its data ack.
        let effects = proposer.receive("ana", &data_q, t2);
        assert_eq!(phase_of(&proposer, "t1"), Phase::Answered, "own data not acked yet");
        let prep_p = prepare_of(&effects).expect("proposer must prepare first");
        assert!(
            !relays(&effects).iter().any(|(_, body)| body["trade"]["kind"] == "ack"),
            "no ack before prepared is durable"
        );
        assert_eq!(prep_p.id, "t1");
        assert_eq!(prep_p.given_bytes, slot_bytes(0x1111, 25));
        assert_eq!(prep_p.received_bytes, slot_bytes(0x2222, 25));
        assert_eq!(prep_p.received_slot, 2);
        let effects = proposer.prepared("t1", t2);
        let ack_p_data = ack_for(&effects, "data");

        let effects = partner.receive("bob", &data_p, t2);
        assert_eq!(phase_of(&partner, "t1"), Phase::Answered, "own data not acked yet");
        let prep_q = prepare_of(&effects).expect("partner must prepare first");
        assert_eq!(prep_q.id, "t1");
        let effects = partner.prepared("t1", t2);
        let ack_q_data = ack_for(&effects, "data");

        // Both data messages acknowledged: each journals committed durably, then becomes confirmed.
        let effects = proposer.receive("ana", &ack_q_data, t2);
        assert_eq!(effects, vec![Effect::Commit("t1".into())]);
        let effects = proposer.journal_committed("t1", t2);
        let view = pages(&effects)[0].clone();
        assert_eq!(view.phase, Phase::Confirmed);
        assert_eq!(view.give, Some(mon_json(0x1111, 0)));
        assert_eq!(view.get, Some(mon_json(0x2222, 2)));
        let effects = partner.receive("bob", &ack_p_data, t2);
        assert_eq!(effects, vec![Effect::Commit("t1".into())]);
        let effects = partner.journal_committed("t1", t2);
        assert_eq!(pages(&effects)[0].phase, Phase::Confirmed);

        // The write job has both PIDs and raw bytes.
        let job = proposer.pending_writes().pop().expect("a write job");
        assert_eq!(job.id, "t1");
        assert_eq!(job.slot, 0);
        assert_eq!(job.given_pid, 0x1111);
        assert_eq!(job.received_pid, 0x2222);
        assert_eq!(job.given_bytes, slot_bytes(0x1111, 25));
        assert_eq!(job.received_bytes, slot_bytes(0x2222, 25));

        // After the verified write, the page sees written and the peer gets done.
        let effects = proposer.mark_written("t1", t3);
        assert_eq!(pages(&effects)[0].phase, Phase::Written);
        let done = message_of(&effects, "done");
        assert!(proposer.pending_writes().is_empty());
        let effects = partner.receive("bob", &done, t3);
        assert_eq!(ack_for(&effects, "done")["trade"]["id"], "t1");
        assert_eq!(phase_of(&partner, "t1"), Phase::Confirmed, "done is informational");

        // The battery save marks it saved.
        let effects = proposer.mark_saved("t1");
        assert_eq!(pages(&effects)[0].phase, Phase::Saved);
        assert_eq!(phase_of(&proposer, "t1"), Phase::Saved);
    }

    #[test]
    fn a_declined_offer_ends_declined_on_both_sides() {
        let mut proposer = Engine::new(None);
        let mut partner = Engine::new(None);
        let t0 = Duration::from_millis(0);
        let effects = proposer
            .offer("t1".into(), "ana".into(), mon(1, 0), t0)
            .expect("offer");
        let offer = message_of(&effects, "offer");
        partner.receive("bob", &offer, t0);

        let effects = partner.decline("t1", t0).expect("decline");
        assert_eq!(pages(&effects)[0].phase, Phase::Declined);
        let answer = message_of(&effects, "answer");
        assert_eq!(answer["trade"]["decline"], true);
        assert!(answer["trade"].get("give").is_none());

        let effects = proposer.receive("ana", &answer, t0);
        assert_eq!(pages(&effects)[0].phase, Phase::Declined);
        assert_eq!(phase_of(&proposer, "t1"), Phase::Declined);
        assert_eq!(phase_of(&partner, "t1"), Phase::Declined);
        assert!(!ack_for(&effects, "answer")["trade"]["id"].is_null());
    }

    #[test]
    fn a_cancel_ends_cancelled_both_ways() {
        let mut proposer = Engine::new(None);
        let mut partner = Engine::new(None);
        let t0 = Duration::from_millis(0);
        let effects = proposer
            .offer("t1".into(), "ana".into(), mon(1, 0), t0)
            .expect("offer");
        partner.receive("bob", &message_of(&effects, "offer"), t0);

        let effects = proposer.cancel("t1", t0).expect("cancel");
        assert_eq!(pages(&effects)[0].phase, Phase::Cancelled);
        let cancel = message_of(&effects, "cancel");
        let effects = partner.receive("bob", &cancel, t0);
        assert_eq!(pages(&effects)[0].phase, Phase::Cancelled);
        assert!(ack_for(&effects, "cancel")["trade"]["id"] == "t1");
        assert_eq!(phase_of(&partner, "t1"), Phase::Cancelled);
    }

    #[test]
    fn duplicate_messages_are_ignored_and_acknowledged_again() {
        let mut proposer = Engine::new(None);
        let mut partner = Engine::new(None);
        let t0 = Duration::from_millis(0);
        let effects = proposer
            .offer("t1".into(), "ana".into(), mon(1, 0), t0)
            .expect("offer");
        let offer = message_of(&effects, "offer");

        partner.receive("bob", &offer, t0);
        let effects = partner.receive("bob", &offer, t0);
        assert!(pages(&effects).is_empty(), "a duplicate offer changes nothing");
        assert_eq!(ack_for(&effects, "offer")["trade"]["id"], "t1");

        let effects = partner.answer("t1", mon(2, 1), t0).expect("answer");
        let answer = message_of(&effects, "answer");
        proposer.receive("ana", &answer, t0);
        let effects = proposer.receive("ana", &answer, t0);
        assert!(pages(&effects).is_empty(), "a duplicate answer changes nothing");
        assert_eq!(phase_of(&proposer, "t1"), Phase::Answered);
        assert_eq!(ack_for(&effects, "answer")["trade"]["id"], "t1");
    }

    #[test]
    fn an_unacknowledged_message_is_resent_until_an_ack_or_the_next_step() {
        let mut proposer = Engine::new(None);
        let t0 = Duration::from_millis(0);
        let effects = proposer
            .offer("t1".into(), "ana".into(), mon(1, 0), t0)
            .expect("offer");
        let offer = message_of(&effects, "offer");

        assert!(relays(&proposer.tick(Duration::from_millis(1_000))).is_empty());
        let resent = proposer.tick(Duration::from_millis(2_000));
        assert_eq!(message_of(&resent, "offer"), offer, "the same offer is sent again");

        // Its ack stops the resend.
        let ack = json!({ "trade": { "kind": "ack", "id": "t1", "of": "offer" } });
        proposer.receive("ana", &ack, Duration::from_millis(2_100));
        assert!(
            relays(&proposer.tick(Duration::from_millis(5_000))).is_empty(),
            "an acked message is not sent again"
        );

        // The next step supersedes a still-unacked message.
        let mut other = Engine::new(None);
        let effects = other
            .offer("t2".into(), "ana".into(), mon(1, 0), t0)
            .expect("offer");
        let offer = message_of(&effects, "offer");
        let answer = json!({ "trade": { "kind": "answer", "id": "t2", "give": mon_json(2, 1), "pid": 2 } });
        other.receive("ana", &answer, Duration::from_millis(100));
        let effects = other.tick(Duration::from_millis(4_000));
        assert!(
            !relays(&effects)
                .iter()
                .any(|(_, body)| body["trade"]["kind"] == "offer" && body == &offer),
            "an offer superseded by an answer is not resent"
        );
    }

    #[test]
    fn an_offer_waits_two_minutes_for_the_friend_to_pick_on_both_sides() {
        let mut proposer = Engine::new(None);
        let mut partner = Engine::new(None);
        let t0 = Duration::from_millis(0);
        let effects = proposer
            .offer("t1".into(), "ana".into(), mon(1, 0), t0)
            .expect("offer");
        partner.receive("bob", &message_of(&effects, "offer"), t0);

        let before = Duration::from_secs(119);
        assert!(pages(&proposer.tick(before)).is_empty(), "the proposer still waits at 119 s");
        assert!(pages(&partner.tick(before)).is_empty(), "the partner can still pick at 119 s");
        assert_eq!(phase_of(&proposer, "t1"), Phase::Offered);
        assert_eq!(phase_of(&partner, "t1"), Phase::Offered);

        let effects = proposer.tick(PICK_WINDOW);
        let view = pages(&effects).into_iter().next().expect("a failed event");
        assert_eq!(view.phase, Phase::Failed);
        assert!(view.error.as_deref().unwrap_or("").contains("timed out"), "{view:?}");
        assert_eq!(phase_of(&proposer, "t1"), Phase::Failed);
        assert_eq!(pages(&partner.tick(PICK_WINDOW))[0].phase, Phase::Failed);
        assert!(
            relays(&proposer.tick(PICK_WINDOW + Duration::from_secs(4))).is_empty(),
            "a failed trade stops sending"
        );
    }

    #[test]
    fn an_answered_trade_still_fails_after_thirty_seconds_without_progress() {
        let mut proposer = Engine::new(None);
        let mut partner = Engine::new(None);
        let t0 = Duration::from_millis(0);
        let effects = proposer
            .offer("t1".into(), "ana".into(), mon(1, 0), t0)
            .expect("offer");
        partner.receive("bob", &message_of(&effects, "offer"), t0);
        let effects = partner.answer("t1", mon(2, 1), t0).expect("answer");
        proposer.receive("ana", &message_of(&effects, "answer"), t0);
        assert_eq!(phase_of(&proposer, "t1"), Phase::Answered);

        assert!(pages(&proposer.tick(Duration::from_secs(29))).is_empty());
        let effects = proposer.tick(GIVE_UP_AFTER);
        let view = pages(&effects).into_iter().next().expect("a failed event");
        assert_eq!(view.phase, Phase::Failed);
        assert!(view.error.as_deref().unwrap_or("").contains("timed out"), "{view:?}");
    }

    #[test]
    fn bad_received_bytes_fail_the_trade() {
        let mut proposer = Engine::new(None);
        let mut partner = Engine::new(None);
        let t0 = Duration::from_millis(0);
        let give_p = mon(0x1111, 0);
        let give_q = mon(0x2222, 2);
        let effects = proposer
            .offer("t1".into(), "ana".into(), give_p, t0)
            .expect("offer");
        partner.receive("bob", &message_of(&effects, "offer"), t0);
        let effects = partner.answer("t1", give_q.clone(), t0).expect("answer");
        proposer.receive("ana", &message_of(&effects, "answer"), t0);
        let effects = proposer.confirm("t1", t0).expect("confirm");
        partner.receive("bob", &message_of(&effects, "confirm"), t0);

        // A data message with one byte flipped: the checksum no longer matches.
        let mut broken = give_q.bytes.expect("bytes");
        broken[100] ^= 0xff;
        let bad = json!({ "trade": {
            "kind": "data", "id": "t1",
            "bytes": super::super::hex_encode(&broken)
        } });
        let effects = partner.receive("bob", &bad, t0);
        let view = pages(&effects).into_iter().next().expect("failed event");
        assert_eq!(view.phase, Phase::Failed);
        assert!(view.error.is_some());
        assert!(
            !relays(&effects).iter().any(|(_, b)| b["trade"]["kind"] == "ack"),
            "invalid data is not acknowledged"
        );
    }

    #[test]
    fn offering_the_same_pokemon_in_two_trades_is_refused() {
        let mut engine = Engine::new(None);
        let now = Duration::from_millis(0);
        engine
            .offer("t1".into(), "ana".into(), mon(0x1111, 0), now)
            .expect("first offer");
        assert!(
            engine
                .offer("t2".into(), "beto".into(), mon(0x1111, 0), now)
                .is_err(),
            "the same offered slot/PID cannot be in two open trades"
        );
        assert!(
            engine
                .offer("t3".into(), "beto".into(), mon(0x1111, 1), now)
                .is_err(),
            "the same offered PID cannot be offered again from another slot"
        );
    }

    #[test]
    fn an_ack_from_a_non_partner_is_ignored() {
        let mut engine = Engine::new(None);
        let now = Duration::from_millis(0);
        engine
            .offer("t1".into(), "ana".into(), mon(0x1111, 0), now)
            .expect("offer");
        let ack = json!({ "trade": { "kind": "ack", "id": "t1", "of": "offer" } });
        engine.receive("mallory", &ack, now);
        let resent = engine.tick(Duration::from_secs(2));
        assert_eq!(
            target_of(&resent, "offer"),
            "ana",
            "only the partner's ack stops the resend"
        );
    }

    #[test]
    fn data_is_acked_only_after_prepared_is_durable_in_the_journal() {
        let (mut proposer, _partner, _data_p, data_q) = to_data_exchange();
        let t = Duration::from_secs(1);
        let effects = proposer.receive("ana", &data_q, t);
        let job = prepare_of(&effects).expect("a prepared job");
        assert!(
            !relays(&effects).iter().any(|(_, body)| body["trade"]["kind"] == "ack"),
            "the data ack waits for durable preparation"
        );
        // The ack is produced only after the prepared line is durably in the journal.
        let dir = TempDir::new("prepared-order");
        let journal = Journal::new(dir.file("trades.jsonl"));
        let save = SaveIdentity {
            path: "/games/copy.sav".into(),
            tid: 7,
            sid: 9,
            name: "Kaehre".into(),
        };
        assert!(
            journal.latest(&job.id).expect("latest").is_none(),
            "not durable yet"
        );
        journal
            .ensure_prepared(&Entry::prepared(&job, save))
            .expect("prepared durable");
        let latest = journal.latest(&job.id).expect("latest").expect("entry");
        assert_eq!(latest.phase, crate::trade::journal::JournalPhase::Prepared);
        let effects = proposer.prepared("t1", t);
        assert_eq!(ack_for(&effects, "data")["trade"]["id"], "t1");
    }

    #[test]
    fn an_in_doubt_trade_shows_as_confirmed_and_waiting_not_as_answered() {
        let (mut proposer, _partner, _data_p, data_q) = to_data_exchange();
        let t = Duration::from_secs(1);
        let mut effects = proposer.receive("ana", &data_q, t);
        effects.extend(proposer.prepared("t1", t));
        effects.extend(proposer.tick(t + Duration::from_secs(5)));
        // What the page shows is the last event it got.
        let view = effects
            .iter()
            .rev()
            .find_map(|e| match e {
                Effect::Page(view) => Some(view.clone()),
                _ => None,
            })
            .expect("the page hears about the wait");
        assert_eq!(view.phase, Phase::Confirmed, "data was exchanged: no Confirm button any more");
        assert_eq!(view.error.as_deref(), Some("Waiting for ana to finish the trade"));
        // Shown as confirmed, but in doubt: nothing may be written until the trade is committed.
        assert!(
            proposer.pending_writes().is_empty(),
            "an in-doubt trade is not a write job: {:?}",
            proposer.pending_writes().len()
        );
    }

    #[test]
    fn an_aborted_trade_stops_asking_its_partner_for_status() {
        let (mut proposer, _partner, _data_p, data_q) = to_data_exchange();
        let t = Duration::from_secs(1);
        proposer.receive("ana", &data_q, t);
        proposer.prepared("t1", t);
        let unknown = json!({ "trade": { "kind": "status", "id": "t1", "state": "unknown" } });
        let is_abort = |e: &Effect| matches!(e, Effect::Abort { .. });
        let is_status_request = |e: &Effect| {
            matches!(e, Effect::Relay { body, .. }
                if body["trade"]["kind"] == "status" && body["trade"].get("state").is_none())
        };
        let effects = proposer.receive("ana", &unknown, t);
        assert!(effects.iter().any(is_abort), "unknown aborts: {effects:?}");
        proposer.journal_aborted("t1", t);
        for later in [10, 20, 30] {
            let effects = proposer.tick(t + Duration::from_secs(later));
            assert!(
                !effects.iter().any(is_status_request),
                "an aborted trade asks nothing more: {effects:?}"
            );
        }
        let again = proposer.receive("ana", &unknown, t + Duration::from_secs(40));
        assert!(!again.iter().any(is_abort), "no second abort (journal line): {again:?}");
    }

    #[test]
    fn no_ram_write_is_allowed_before_the_partners_ack_of_our_data() {
        let (mut proposer, mut partner, data_p, data_q) = to_data_exchange();
        let t = Duration::from_secs(1);
        let dir = TempDir::new("prepared-write-gate");
        let proposer_journal = Journal::new(dir.file("proposer.jsonl"));
        let partner_journal = Journal::new(dir.file("partner.jsonl"));
        let save = SaveIdentity {
            path: "/games/copy.sav".into(),
            tid: 7,
            sid: 9,
            name: "Kaehre".into(),
        };

        // Proposer prepares and acks the partner's data, but the partner has not prepared/acked
        // the proposer's data yet.
        let effects = proposer.receive("ana", &data_q, t);
        let job = prepare_of(&effects).expect("proposer prepares");
        proposer_journal
            .ensure_prepared(&Entry::prepared(&job, save.clone()))
            .expect("durable");
        let effects = proposer.prepared("t1", t);
        assert!(relays(&effects).iter().any(|(_, b)| b["trade"]["kind"] == "ack"));
        assert!(
            proposer.pending_writes().is_empty(),
            "no RAM write before the partner acked our data"
        );
        assert_eq!(phase_of(&proposer, "t1"), Phase::Answered);

        // The partner prepares and acks the proposer's data; only then may the write happen.
        let effects = partner.receive("bob", &data_p, t);
        let partner_job = prepare_of(&effects).expect("partner prepares");
        partner_journal
            .ensure_prepared(&Entry::prepared(&partner_job, save))
            .expect("durable");
        let effects = partner.prepared("t1", t);
        let ack_from_partner = ack_for(&effects, "data");
        let effects = proposer.receive("ana", &ack_from_partner, t);
        assert_eq!(effects, vec![Effect::Commit("t1".into())]);
        assert!(
            proposer.pending_writes().is_empty(),
            "no write until the committed record is durable"
        );
        let effects = proposer.journal_committed("t1", t);
        assert_eq!(pages(&effects)[0].phase, Phase::Confirmed);
        assert_eq!(proposer.pending_writes().len(), 1);
    }

    fn status_request_of(effects: &[Effect]) -> Value {
        relays(effects)
            .into_iter()
            .find_map(|(_, body)| {
                let trade = &body["trade"];
                (trade["kind"].as_str() == Some("status") && trade.get("state").is_none())
                    .then_some(body)
            })
            .unwrap_or_else(|| panic!("no status request in {effects:?}"))
    }

    fn status_answer_of(effects: &[Effect], state: &str) -> Value {
        relays(effects)
            .into_iter()
            .find_map(|(_, body)| {
                let trade = &body["trade"];
                (trade["kind"].as_str() == Some("status")
                    && trade["state"].as_str() == Some(state))
                .then_some(body)
            })
            .unwrap_or_else(|| panic!("no status answer {state} in {effects:?}"))
    }

    fn abort_of(effects: &[Effect]) -> Option<WriteJob> {
        effects.iter().find_map(|effect| match effect {
            Effect::Abort { job, .. } => job.as_ref().map(|job| (**job).clone()),
            _ => None,
        })
    }

    #[test]
    fn a_prepared_uncommitted_entry_waits_in_doubt_and_unknown_aborts_both_sides() {
        let (mut proposer, mut partner, data_p, data_q) = to_data_exchange();
        let t = Duration::from_secs(1);
        let effects = proposer.receive("ana", &data_q, t);
        let job = prepare_of(&effects).expect("prepared job");
        let effects = proposer.prepared("t1", t);
        let waiting = pages(&effects).into_iter().next().expect("waiting page event");
        assert_eq!(
            waiting.error.as_deref(),
            Some("Waiting for ana to finish the trade")
        );
        assert!(
            proposer.pending_writes().is_empty(),
            "no RAM write while in doubt"
        );

        // A restarts with only its durable prepared journal; it sends status{id} to the partner.
        let mut a_restarted = Engine::new(None);
        a_restarted.seed_journal(std::iter::once(JournalNote {
            id: "t1".into(),
            partner: "ana".into(),
            state: JournalState::Prepared,
            received_hex: super::super::hex_encode(&job.received_bytes),
            given_pid: 0,
            settled: false,
        }));
        let effects = a_restarted.tick(Duration::from_millis(0));
        let request = status_request_of(&effects);
        assert_eq!(request["trade"]["id"], "t1");

        // B received A's data but never prepared: it aborts locally (with its job so it can be
        // journaled aborted) and answers unknown.
        let effects = partner.receive("bob", &data_p, t);
        assert!(prepare_of(&effects).is_some());
        let status_request = json!({ "trade": { "kind": "status", "id": "t1" } });
        let effects = partner.receive("bob", &status_request, t);
        let abort_job = abort_of(&effects).expect("partner aborts with a journalable job");
        assert_eq!(abort_job.id, "t1");
        let unknown = status_answer_of(&effects, "unknown");
        assert_eq!(unknown["trade"]["id"], "t1");
        assert_eq!(
            partner.view("t1").expect("trade").phase,
            Phase::Failed,
            "the non-prepared partner is aborted too"
        );

        // A receives unknown: it must journal aborted and never write.
        let effects = a_restarted.receive("ana", &unknown, Duration::from_secs(2));
        assert!(
            effects.iter().any(|effect| matches!(effect, Effect::Abort { id, .. } if id == "t1")),
            "unknown aborts the prepared entry"
        );
        assert!(pages(&effects).is_empty());
        assert!(
            a_restarted.tick(Duration::from_secs(4)).iter().all(|effect| {
                !matches!(effect, Effect::Relay { body, .. }
                    if body["trade"]["kind"] == "status")
            }),
            "an aborted entry stops polling"
        );
    }

    #[test]
    fn both_prepared_with_lost_final_ack_commit_from_status_and_writes() {
        let (_proposer, _partner, _data_p, _data_q) = to_data_exchange();
        let received_hex = super::super::hex_encode(&slot_bytes(0x2222, 25));
        let mut a_restarted = Engine::new(None);
        a_restarted.seed_journal(std::iter::once(JournalNote {
            id: "t1".into(),
            partner: "ana".into(),
            state: JournalState::Prepared,
            received_hex: received_hex.clone(),
            given_pid: 0,
            settled: false,
        }));
        let mut b_restarted = Engine::new(None);
        b_restarted.seed_journal(std::iter::once(JournalNote {
            id: "t1".into(),
            partner: "bob".into(),
            state: JournalState::Committed,
            received_hex: super::super::hex_encode(&slot_bytes(0x1111, 25)),
            given_pid: 0,
            settled: false,
        }));

        let effects = a_restarted.tick(Duration::from_millis(0));
        let request = status_request_of(&effects);
        let effects = b_restarted.receive("bob", &request, Duration::from_millis(0));
        let committed = status_answer_of(&effects, "committed");
        let effects = a_restarted.receive("ana", &committed, Duration::from_secs(2));
        assert!(
            effects.contains(&Effect::Commit("t1".into())),
            "a committed status answer emits the durable commit: {effects:?}"
        );
        assert!(pages(&effects).is_empty());
        // Once journaled committed, enforcement can write the received slot (no partner message).
        let job = WriteJob {
            id: "t1".into(),
            partner: "ana".into(),
            slot: 0,
            given_pid: 0x1111,
            given_bytes: slot_bytes(0x1111, 25),
            received_pid: 0x2222,
            received_bytes: slot_bytes(0x2222, 25),
            received_slot: 2,
            role: Role::Proposer,
        };
        let save = SaveIdentity {
            path: "/games/copy.sav".into(),
            tid: 7,
            sid: 9,
            name: "Kaehre".into(),
        };
        let mut entry = Entry::prepared(&job, save);
        let layout = crate::emu::ram::layout_for_game_code(b"IMWE");
        let ptr = crate::emu::ram::DS_RAM_START + 0x100;
        let mut memory =
            vec![0u8; (0x100 + layout.slots_offset as usize) + 220 * 6];
        memory[0x24..0x28].copy_from_slice(&ptr.to_le_bytes());
        let count_at = 0x100 + layout.count_offset as usize;
        memory[count_at..count_at + 4].copy_from_slice(&1u32.to_le_bytes());
        let slot_at = 0x100 + layout.slots_offset as usize;
        memory[slot_at..slot_at + 220].copy_from_slice(&slot_bytes(0x1111, 25));
        assert!(
            crate::trade::executor::reconcile_plan(&memory, layout, &entry, None)
                .expect("no error")
                .is_none(),
            "prepared in doubt never writes"
        );
        entry.phase = crate::trade::journal::JournalPhase::Committed;
        let plan = crate::trade::executor::reconcile_plan(&memory, layout, &entry, None)
            .expect("no error")
            .expect("a committed entry writes");
        assert_eq!(plan.bytes, slot_bytes(0x2222, 25));
        // A prepared-status answer works too: both prepared commits the requester.
        let mut a2 = Engine::new(None);
        a2.seed_journal(std::iter::once(JournalNote {
            id: "t1".into(),
            partner: "ana".into(),
            state: JournalState::Prepared,
            received_hex: super::super::hex_encode(&slot_bytes(0x2222, 25)),
            given_pid: 0,
            settled: false,
        }));
        let request = status_request_of(&a2.tick(Duration::from_millis(0)));
        let effects = a2.receive(
            "ana",
            &json!({ "trade": { "kind": "status", "id": "t1", "state": "prepared" } }),
            Duration::from_secs(1),
        );
        assert!(effects.contains(&Effect::Commit("t1".into())));
        let _ = request;
    }

    #[test]
    fn blocking_a_duplicate_surfaces_the_error_without_ending_the_trade() {
        let mut engine = Engine::new(None);
        let now = Duration::from_millis(0);
        engine
            .offer("t1".into(), "ana".into(), mon(0x1111, 0), now)
            .expect("offer");
        let effects = engine.block(
            "t1",
            crate::trade::executor::DUPLICATE_ERROR.to_string(),
            now,
        );
        let view = pages(&effects)[0].clone();
        assert_eq!(view.phase, Phase::Offered);
        assert_eq!(
            view.error.as_deref(),
            Some(crate::trade::executor::DUPLICATE_ERROR)
        );
        assert_ne!(phase_of(&engine, "t1"), Phase::Failed);
    }

    #[test]
    fn an_unsettled_journal_entry_reserves_its_given_pokemon_after_a_restart() {
        let journaled = |settled: bool| JournalNote {
            id: "old".into(),
            partner: "beto".into(),
            state: JournalState::Committed,
            received_hex: super::super::hex_encode(&slot_bytes(0x2222, 25)),
            given_pid: 0x1111,
            settled,
        };
        let t0 = Duration::from_secs(1);
        let mut engine = Engine::new(None);
        engine.seed_journal(std::iter::once(journaled(false)));
        assert!(
            engine.offer("t2".into(), "carla".into(), mon(0x1111, 2), t0).is_err(),
            "a Pokémon promised in an unsettled trade cannot be offered to anyone else"
        );
        let mut engine = Engine::new(None);
        engine.seed_journal(std::iter::once(journaled(true)));
        assert!(
            engine.offer("t2".into(), "carla".into(), mon(0x1111, 2), t0).is_ok(),
            "a saved trade no longer reserves anything"
        );
    }

    #[test]
    fn a_replayed_data_for_a_committed_journal_id_is_answered_with_ack_only() {
        let received = slot_bytes(0x2222, 25);
        let mut engine = Engine::new(None);
        engine.seed_journal(std::iter::once(JournalNote {
            id: "t1".into(),
            partner: "ana".into(),
            state: JournalState::Committed,
            received_hex: super::super::hex_encode(&received),
            given_pid: 0,
            settled: false,
        }));
        let data = json!({ "trade": {
            "kind": "data",
            "id": "t1",
            "bytes": super::super::hex_encode(&received),
        } });
        let effects = engine.receive("ana", &data, Duration::from_secs(1));
        assert_eq!(effects.len(), 1, "ack only: {effects:?}");
        match &effects[0] {
            Effect::Relay { to, body } => {
                assert_eq!(to, "ana");
                assert_eq!(
                    *body,
                    json!({ "trade": { "kind": "ack", "id": "t1", "of": "data" } })
                );
            }
            other => panic!("expected the ack relay, got {other:?}"),
        }
        // A status request is answered from the journal, and only by the partner.
        let request = json!({ "trade": { "kind": "status", "id": "t1" } });
        assert!(engine.receive("mallory", &request, Duration::from_secs(1)).is_empty());
        let effects = engine.receive("ana", &request, Duration::from_secs(1));
        assert_eq!(status_answer_of(&effects, "committed")["trade"]["id"], "t1");

        // A replayed ack for a committed id changes nothing.
        let ack = json!({ "trade": { "kind": "ack", "id": "t1", "of": "data" } });
        assert!(engine.receive("ana", &ack, Duration::from_secs(1)).is_empty());
    }

    #[test]
    fn a_recovered_prepared_journal_id_answers_status_data_and_ack() {
        let received = slot_bytes(0x2222, 25);
        let mut engine = Engine::new(None);
        engine.seed_journal(std::iter::once(JournalNote {
            id: "t1".into(),
            partner: "ana".into(),
            state: JournalState::Prepared,
            received_hex: super::super::hex_encode(&received),
            given_pid: 0,
            settled: false,
        }));
        let request = json!({ "trade": { "kind": "status", "id": "t1" } });
        let effects = engine.receive("ana", &request, Duration::from_millis(0));
        assert_eq!(status_answer_of(&effects, "prepared")["trade"]["id"], "t1");
        let data = json!({ "trade": { "kind": "data", "id": "t1", "bytes": super::super::hex_encode(&received) } });
        let effects = engine.receive("ana", &data, Duration::from_millis(0));
        assert_eq!(ack_for(&effects, "data")["trade"]["id"], "t1");
        let ack = json!({ "trade": { "kind": "ack", "id": "t1", "of": "data" } });
        let effects = engine.receive("ana", &ack, Duration::from_millis(0));
        assert!(effects.contains(&Effect::Commit("t1".into())));
    }

    #[test]
    fn cancel_is_refused_after_prepare_and_an_incoming_cancel_does_not_stop_it() {
        let (mut proposer, _partner, _data_p, data_q) = to_data_exchange();
        let t = Duration::from_secs(1);
        let effects = proposer.receive("ana", &data_q, t);
        let job = prepare_of(&effects).expect("prepared job");
        let dir = TempDir::new("cancel-after-prepare");
        let journal = Journal::new(dir.file("trades.jsonl"));
        journal
            .ensure_prepared(&Entry::prepared(
                &job,
                SaveIdentity {
                    path: "/games/copy.sav".into(),
                    tid: 7,
                    sid: 9,
                    name: "Kaehre".into(),
                },
            ))
            .expect("durable");
        proposer.prepared("t1", t);

        let error = proposer.cancel("t1", t).expect_err("cancel refused after prepare");
        assert!(error.contains("prepared"), "{error}");
        assert_eq!(phase_of(&proposer, "t1"), Phase::Answered);

        let cancel = json!({ "trade": { "kind": "cancel", "id": "t1" } });
        let effects = proposer.receive("ana", &cancel, t);
        assert!(
            !pages(&effects).iter().any(|view| view.phase == Phase::Cancelled),
            "an incoming cancel after prepare is refused"
        );
        assert_ne!(phase_of(&proposer, "t1"), Phase::Cancelled);
    }

    #[test]
    fn data_for_a_pokemon_already_in_the_party_is_refused_before_prepare() {
        let (mut proposer, _partner, _data_p, data_q) = to_data_exchange();
        let t = Duration::from_secs(1);
        proposer.set_party_pids(&[0x1111, 0x2222]);
        let effects = proposer.receive("ana", &data_q, t);
        assert!(prepare_of(&effects).is_none(), "no prepared job");
        assert!(
            !relays(&effects).iter().any(|(_, body)| body["trade"]["kind"] == "ack"),
            "nothing is acknowledged"
        );
        let view = pages(&effects).into_iter().next().expect("failed event");
        assert_eq!(view.phase, Phase::Failed);
        assert!(
            view.error.as_deref().unwrap_or("").contains("already in your party"),
            "{view:?}"
        );
    }

    #[test]
    fn the_partner_learns_that_the_trade_was_refused_as_a_duplicate() {
        let (mut proposer, mut partner, data_p, data_q) = to_data_exchange();
        let t = Duration::from_secs(1);
        let effects = partner.receive("bob", &data_p, t);
        assert!(prepare_of(&effects).is_some(), "the partner prepares");
        partner.prepared("t1", t);
        proposer.set_party_pids(&[0x1111, 0x2222]);
        proposer.receive("ana", &data_q, t);
        assert_eq!(phase_of(&proposer, "t1"), Phase::Failed);

        let request = json!({ "trade": { "kind": "status", "id": "t1" } });
        let answer = status_answer_of(&proposer.receive("ana", &request, t), "aborted");
        assert_eq!(answer["trade"]["reason"], "duplicate");

        let effects = partner.receive("bob", &answer, t);
        assert!(effects.iter().any(|e| matches!(e, Effect::Abort { .. })), "{effects:?}");
        let effects = partner.journal_aborted("t1", t);
        let view = pages(&effects).into_iter().next().expect("failed event");
        assert_eq!(view.phase, Phase::Failed);
        assert_eq!(
            view.error.as_deref(),
            Some("bob already has the Pokémon you offered in their party")
        );
    }

    #[test]
    fn an_abort_without_a_reason_keeps_the_generic_text() {
        let (_proposer, mut partner, data_p, _data_q) = to_data_exchange();
        let t = Duration::from_secs(1);
        partner.receive("bob", &data_p, t);
        partner.prepared("t1", t);
        let answer = json!({ "trade": { "kind": "status", "id": "t1", "state": "aborted" } });
        partner.receive("bob", &answer, t);
        let view = pages(&partner.journal_aborted("t1", t)).into_iter().next().expect("failed");
        assert_eq!(view.error.as_deref(), Some("the partner did not prepare the trade"));
    }

    #[test]
    fn a_replayed_id_never_enters_the_engine_as_new_after_a_restart() {
        let mut engine = Engine::new(None);
        engine.note_journaled(std::iter::once("old".to_string()));
        let offer = json!({ "trade": {
            "kind": "offer",
            "id": "old",
            "give": mon_json(0x1111, 0),
            "pid": 0x1111,
        } });
        let effects = engine.receive("ana", &offer, Duration::from_millis(0));
        assert!(effects.is_empty(), "a journaled id is refused");
        assert!(engine.views().is_empty());

        // A terminal id in the same session is refused too.
        let mut live = Engine::new(None);
        let now = Duration::from_millis(0);
        live.offer("t1".into(), "ana".into(), mon(1, 0), now)
            .expect("offer");
        live.cancel("t1", now).expect("cancel");
        let replay = json!({ "trade": {
            "kind": "offer",
            "id": "t1",
            "give": mon_json(0x3333, 0),
            "pid": 0x3333,
        } });
        let effects = live.receive("beto", &replay, now);
        assert!(effects.is_empty());
        assert_eq!(live.views().len(), 1);
    }

    #[test]
    fn received_bytes_announcing_another_pid_fail_the_trade() {
        let mut proposer = Engine::new(None);
        let mut partner = Engine::new(None);
        let t0 = Duration::from_millis(0);
        let effects = proposer
            .offer("t1".into(), "ana".into(), mon(0x1111, 0), t0)
            .expect("offer");
        partner.receive("bob", &message_of(&effects, "offer"), t0);
        let effects = partner.answer("t1", mon(0x2222, 2), t0).expect("answer");
        proposer.receive("ana", &message_of(&effects, "answer"), t0);
        let effects = proposer.confirm("t1", t0).expect("confirm");
        partner.receive("bob", &message_of(&effects, "confirm"), t0);

        // Valid checksummed bytes, but for another Pokémon (PID 0x9999).
        let wrong = json!({ "trade": {
            "kind": "data", "id": "t1",
            "bytes": super::super::hex_encode(&slot_bytes(0x9999, 25))
        } });
        let effects = proposer.receive("ana", &wrong, t0);
        let view = pages(&effects).into_iter().next().expect("failed event");
        assert_eq!(view.phase, Phase::Failed);
        assert!(view.error.as_deref().unwrap_or("").to_lowercase().contains("pid"));
    }
}

#[cfg(test)]
mod via_tests {
    use super::*;
    use crate::trade::test_support::{mon, slot_bytes};

    fn mon_with(slot: u8, pid: u32) -> Mon {
        let mut mon = mon(pid, slot);
        mon.json["slot"] = json!(slot);
        mon
    }

    fn message_of(effects: &[Effect], kind: &str) -> Value {
        effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Relay { body, .. } if body["trade"]["kind"].as_str() == Some(kind) => {
                    Some(body.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no relay message of kind {kind} in {effects:?}"))
    }

    #[test]
    fn a_game_offer_carries_via_game_to_the_partner_and_the_page() {
        let mut proposer = Engine::new(None);
        let give = mon_with(0, 0x1111);
        let effects = proposer
            .offer_game("t1".into(), "ana".into(), give, Duration::from_millis(0))
            .expect("game offer");
        let offer = message_of(&effects, "offer");
        assert_eq!(offer["trade"]["via"], "game");
        let page = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Page(view) => Some(view.json()),
                _ => None,
            })
            .expect("page view");
        assert_eq!(page["via"], "game");

        let mut partner = Engine::new(None);
        partner.receive("bob", &offer, Duration::from_millis(0));
        assert_eq!(
            partner.view("t1").expect("received trade").via.as_deref(),
            Some("game"),
            "the partner sees the trade as an in-game trade"
        );

        // A plain Binder offer keeps the old message and page shape (no via field).
        let mut plain = Engine::new(None);
        let effects = plain
            .offer("t2".into(), "ana".into(), mon_with(0, 0x2222), Duration::from_millis(0))
            .expect("offer");
        let offer = message_of(&effects, "offer");
        assert!(offer["trade"].get("via").is_none(), "{offer}");
        let page = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Page(view) => Some(view.json()),
                _ => None,
            })
            .expect("page view");
        assert!(page.get("via").is_none(), "{page}");
        let _ = slot_bytes;
    }
}
