//! PvP link battles (step 3, odd task L31): the pure battle session state machine and the pure
//! RAM driver (stubs, install conditions, table patch, rings, MAC), plus the emulator-thread
//! runtime that connects them to the relay, the page and the game's RAM.

pub mod ram;
pub mod runtime;
pub mod session;

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use session::BattleCommand;

/// One page battle command with the channel the Tauri command answers on, so a refused command
/// reaches the page as an error.
pub struct Request {
    pub action: BattleCommand,
    pub reply: Option<Sender<Result<(), String>>>,
}

/// A handle the page's Tauri commands use to send battle actions to the emulator thread.
#[derive(Clone, Debug)]
pub struct Handle {
    tx: Sender<Request>,
}

impl Handle {
    /// Accept a friend's open invite.
    pub fn accept(&self, id: String) -> Result<(), String> {
        self.request(BattleCommand::Accept { id })
    }

    /// Decline (reject) a friend's open invite.
    pub fn decline(&self, id: String) -> Result<(), String> {
        self.request(BattleCommand::Decline { id })
    }

    /// Cancel the battle (wait screen or running link: raises the game's connection error).
    pub fn cancel(&self, id: String) -> Result<(), String> {
        self.request(BattleCommand::Cancel { id })
    }

    fn request(&self, action: BattleCommand) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Request {
                action,
                reply: Some(tx),
            })
            .map_err(|_| "The game is not running.".to_string())?;
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(result) => result,
            Err(_) => Err("The game did not answer the battle command.".to_string()),
        }
    }
}

/// The emulator thread's end of the page battle action channel.
pub struct Inbox {
    rx: Receiver<Request>,
}

impl Inbox {
    /// Every request queued since the last call, in order.
    pub fn requests(&self) -> Vec<Request> {
        let mut requests = Vec::new();
        while let Ok(request) = self.rx.try_recv() {
            requests.push(request);
        }
        requests
    }
}

/// Create the page-command channel for battles.
pub fn channel() -> (Handle, Inbox) {
    let (tx, rx) = mpsc::channel();
    (Handle { tx }, Inbox { rx })
}

/// A random 128-bit battle id (`b` + 32 hex digits).
#[must_use]
pub fn new_id() -> String {
    crate::trade::new_prefixed_id('b')
}
