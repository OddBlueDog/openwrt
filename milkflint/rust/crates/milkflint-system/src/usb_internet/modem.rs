//! A modem asked through `uqmi` or `umbim`, and given its PIN.

use std::time::Duration;

use milkflint_core::SecretString;
use milkflint_sys::{Cmd, Output, Runner};
use tokio::time::Instant;

use super::model::{Reading, Sim};
use super::{umbim, uqmi};

const UQMI: &str = "/sbin/uqmi";
const UMBIM: &str = "/sbin/umbim";
/// How long one question may take, in all.
const WITHIN: Duration = Duration::from_secs(8);
/// How long one that can't say how its SIM is yet is asked again (netifd's
/// qmi.sh waits about as long), and how far apart.
const WAKING: Duration = Duration::from_secs(10);
const BETWEEN: Duration = Duration::from_secs(1);

/// How it's spoken to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Qmi,
    /// `transaction`: the next of the session netifd holds open, which is
    /// then left open; `None` when nothing is connected.
    Mbim {
        transaction: Option<u32>,
    },
}

/// A SIM's state, and what it takes to send it a PIN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    pub sim: Sim,
    /// The command that sends it one.
    pub verify: &'static str,
}

#[derive(Debug)]
pub struct Modem<'a, R> {
    runner: &'a R,
    device: &'a str,
    protocol: Protocol,
}

impl<'a, R: Runner> Modem<'a, R> {
    pub const fn new(runner: &'a R, device: &'a str, protocol: Protocol) -> Self {
        Self {
            runner,
            device,
            protocol,
        }
    }

    /// Next MBIM transaction id after any commands run on this modem.
    pub const fn transaction(&self) -> Option<u32> {
        match self.protocol {
            Protocol::Qmi => None,
            Protocol::Mbim { transaction } => transaction,
        }
    }

    fn command(&mut self, ask: &[&str]) -> Cmd {
        let cmd = match &mut self.protocol {
            Protocol::Qmi => Cmd::new(UQMI).args(["-s", "-d", self.device, "-t", "3000"]),
            Protocol::Mbim { transaction } => {
                // `-n`: never close, which would end the connection
                let mut cmd = Cmd::new(UMBIM).arg("-n");
                if let Some(t) = transaction {
                    if *t == 0 {
                        *t = 1;
                    }
                    cmd = cmd.args(["-t", &t.to_string()]);
                    let next = t.wrapping_add(1);
                    *t = if next == 0 { 1 } else { next };
                }
                cmd.args(["-d", self.device])
            }
        };
        cmd.args(ask).timeout(WITHIN)
    }

    /// The answer, empty when the program couldn't run or ran out of time.
    async fn ask(&mut self, ask: &[&str]) -> Output {
        let cmd = self.command(ask);
        self.runner.run(cmd).await.unwrap_or_default()
    }

    /// [`Self::sim`], asked again while it can't say: a modem just plugged in,
    /// or one still busy with the PIN.
    pub async fn waking_sim(&mut self) -> Asked {
        let start = Instant::now();
        loop {
            let asked = self.sim().await;
            if asked.sim != Sim::Unknown || start.elapsed() >= WAKING {
                return asked;
            }
            tokio::time::sleep(BETWEEN).await;
        }
    }

    pub async fn sim(&mut self) -> Asked {
        if self.protocol == Protocol::Qmi {
            // as netifd's qmi.sh: DMS first, UIM where the modem has only that
            let dms = uqmi::dms_sim(&self.ask(&["--get-pin-status"]).await.stdout_text());
            if let Some(sim) = dms {
                return Asked {
                    sim,
                    verify: "--verify-pin1",
                };
            }
            let uim = self.ask(&["--uim-get-sim-state"]).await.stdout_text();
            return Asked {
                sim: uqmi::uim_sim(&uim).unwrap_or_default(),
                verify: "--uim-verify-pin1",
            };
        }
        let mut sim = umbim::sim(&self.ask(&["pinstate"]).await.stderr_text());
        if sim == Sim::Unknown && umbim::sim_missing(&self.ask(&["subscriber"]).await.stdout_text())
        {
            sim = Sim::Missing;
        }
        Asked {
            sim,
            verify: "unlock",
        }
    }

    /// Sends the PIN, once, by the one command that fits. What came of it is
    /// read from the SIM afterwards, not from this.
    pub async fn verify(&mut self, asked: Asked, pin: &SecretString) {
        let _: Output = self.ask(&[asked.verify, pin.expose()]).await;
    }

    /// Tells a QMI modem whether it may use other networks than its own,
    /// which netifd's `qmi` never asks it to mind. (`mbim` does, itself.)
    pub async fn allow_roaming(&mut self, allow: bool) {
        if self.protocol == Protocol::Qmi {
            let preference = if allow { "any" } else { "off" };
            let _: Output = self.ask(&["--set-network-roaming", preference]).await;
        }
    }

    pub async fn reading(&mut self) -> Reading {
        let mut reading = Reading::default();
        if self.protocol == Protocol::Qmi {
            let serving = self.ask(&["--get-serving-system"]).await;
            uqmi::serving(&serving.stdout_text(), &mut reading);
            let signal = self.ask(&["--get-signal-info"]).await;
            uqmi::signal(&signal.stdout_text(), &mut reading);
            let cell = self.ask(&["--get-lte-cphy-ca-info"]).await;
            reading.band = uqmi::band(&cell.stdout_text());
        } else {
            let registration = self.ask(&["registration"]).await;
            umbim::registration(&registration.stdout_text(), &mut reading);
        }
        reading
    }
}
