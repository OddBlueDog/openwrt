//! The saved PIN's file, and the one way it reaches a SIM.
//!
//! netifd never has the PIN: its `qmi.sh` sends a `pincode` twice on a wrong
//! one, and `mbim.sh` at every start, however few tries are left. It's kept
//! here instead, with what became of it, on the flash (so it holds across
//! restarts), and sent only as [`model::decide`] allows.

use std::io;

use milkflint_core::SecretString;
use milkflint_core::fs::FileLock;
use milkflint_sys::{Root, Runner};

use super::model::{self, Saved, Sim, Step, Verdict};
use super::modem::{Asked, Modem};

/// Kept through upgrades (milkflint-ui's conffiles); read by root only.
pub const PIN_FILE: &str = "/etc/milkflint/sim-pin";
const LOCK: &str = "/var/lock/milkflint-usb-internet";

#[derive(Debug, Clone)]
pub struct Guard {
    root: Root,
}

impl Guard {
    pub const fn new(root: Root) -> Self {
        Self { root }
    }

    /// Held over everything that reads the PIN's file and then writes it, or
    /// touches the SIM: a plug event and a save can come at once.
    ///
    /// # Errors
    /// The lock file can't be made.
    pub async fn lock(&self) -> io::Result<FileLock> {
        let path = self.root.path(LOCK);
        tokio::task::spawn_blocking(move || FileLock::acquire(&path))
            .await
            .map_err(io::Error::other)?
    }

    pub fn saved(&self) -> Option<Saved> {
        Saved::parse(&self.root.read(PIN_FILE).ok().flatten()?)
    }

    /// What became of the saved PIN, given how the SIM is now. One that's
    /// ready took the PIN last sent, though the modem didn't say so then.
    pub fn verdict(&self, sim: Sim) -> Option<Verdict> {
        let mut saved = self.saved()?;
        if sim == Sim::Ready && saved.verdict == Verdict::Sent {
            saved.verdict = Verdict::Accepted;
            if let Err(e) = self.write(&saved) {
                tracing::warn!("{PIN_FILE}: {e}");
            }
        }
        Some(saved.verdict)
    }

    fn write(&self, saved: &Saved) -> io::Result<()> {
        if let Some(dir) = self.root.path(PIN_FILE).parent() {
            std::fs::create_dir_all(dir)?;
        }
        self.root
            .write_atomic(PIN_FILE, saved.text().as_bytes(), 0o600)
    }

    /// Keeps a PIN the user typed.
    ///
    /// # Errors
    /// It can't be written.
    pub fn enter(&self, pin: SecretString) -> io::Result<()> {
        self.write(&Saved::entered(self.saved().as_ref(), pin))
    }

    /// Sends the saved PIN if the SIM asks for it and it may go. Call with
    /// [`Self::lock`] held.
    pub async fn unlock<R: Runner>(&self, modem: &mut Modem<'_, R>, asked: Asked, confirmed: bool) {
        let saved = self.saved();
        let step = model::decide(asked.sim, saved.as_ref().map(|s| s.verdict), confirmed);
        let (Step::Send, Some(mut saved)) = (step, saved) else {
            return;
        };
        // written first: without the note that it went, it doesn't go
        saved.verdict = Verdict::Sent;
        if let Err(e) = self.write(&saved) {
            tracing::warn!("the SIM PIN wasn't sent: {PIN_FILE}: {e}");
            return;
        }
        modem.verify(asked, &saved.pin).await;
        let after = modem.waking_sim().await.sim;
        saved.verdict = model::verdict(asked.sim, after);
        if let Err(e) = self.write(&saved) {
            // stays `sent`, which is never sent again by itself
            tracing::warn!("{PIN_FILE}: {e}");
        }
        if saved.verdict != Verdict::Accepted {
            tracing::warn!("the SIM didn't take its PIN: not sending it again");
        }
    }
}
