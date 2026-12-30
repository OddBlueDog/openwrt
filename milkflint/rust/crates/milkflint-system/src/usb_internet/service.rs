//! What the feature does: tells what's on the port, unlocks a SIM, and on a
//! plug event sets the connection going.

use std::io;
use std::ops::Deref;
use std::sync::Arc;

use milkflint_core::SecretString;
use milkflint_sys::{Host, Runner, SystemRunner};

use super::guard::Guard;
use super::model::{self, Generation, Hold, Reading, Sim, Step, Verdict};
use super::modem::{Modem, Protocol};
use super::netifd::{self, Interface, State};
use super::usb::{self, Found, Kind};
use super::wire::{self, Pin, SimState, Status};

/// The feature on its router.
#[derive(Debug)]
pub struct Service<R = SystemRunner>(pub Host<R>);

impl<R> Deref for Service<R> {
    type Target = Host<R>;

    fn deref(&self) -> &Host<R> {
        &self.0
    }
}

/// The modem's interface and how netifd has it.
struct Link {
    interface: Option<Interface>,
    state: State,
}

impl<R: Runner> Service<R> {
    fn guard(&self) -> Guard {
        Guard::new(self.root.clone())
    }

    /// The interface for this modem: the one that names it, before one left
    /// over from another; then the pages' own.
    async fn link(&self, found: &Found) -> Link {
        let interface = netifd::interfaces(&self.root)
            .into_iter()
            .filter(|i| i.serves(found.kind))
            .min_by_key(|i| (i.device != found.device, !i.marked));
        let state = match &interface {
            Some(i) => netifd::state(&*self.runner, i).await,
            None => State::default(),
        };
        Link { interface, state }
    }

    /// How to speak to the modem without disturbing netifd; `None` when that
    /// can't be done now (MBIM, while netifd holds or is making a session
    /// whose next transaction isn't known).
    async fn protocol(&self, kind: Kind, link: &Link) -> Option<Protocol> {
        if kind == Kind::Qmi {
            return Some(Protocol::Qmi);
        }
        if link.state.pending {
            return None;
        }
        let transaction = match &link.interface {
            Some(i) if link.state.up => {
                Some(netifd::mbim_transaction(&*self.runner, &i.name).await?)
            }
            _ => None,
        };
        Some(Protocol::Mbim { transaction })
    }

    pub async fn status(&self) -> Status {
        let Some(found) = usb::find(&self.root) else {
            return Status::default();
        };
        let modem = if found.kind.is_modem() {
            Some(self.modem_status(&found).await)
        } else {
            None
        };
        Status {
            kind: match found.kind {
                Kind::Qmi => wire::Kind::Qmi,
                Kind::Mbim => wire::Kind::Mbim,
                Kind::Phone => wire::Kind::Phone,
                Kind::Iphone => wire::Kind::Iphone,
            },
            name: found.name,
            device: found.device,
            shared: usb::shared(&self.root),
            modem,
        }
    }

    async fn modem_status(&self, found: &Found) -> wire::Modem {
        // waits out a connect, so the modem is asked one thing at a time
        let guard = self.guard();
        let lock = guard.lock().await;
        let link = self.link(found).await;
        let own_pin = link.interface.as_ref().is_some_and(|i| i.own_pin);
        let protocol = match &lock {
            Ok(_) => self.protocol(found.kind, &link).await,
            // something else may be asking it, or sending its PIN
            Err(e) => {
                tracing::warn!("the modem isn't asked: its lock can't be taken: {e}");
                None
            }
        };
        let Some(protocol) = protocol else {
            return wire::Modem {
                busy: true,
                pin: pin_state(Sim::Unknown, guard.verdict(Sim::Unknown), own_pin),
                ..wire::Modem::default()
            };
        };
        let start_tid = match protocol {
            Protocol::Mbim { transaction } => transaction,
            Protocol::Qmi => None,
        };
        let mut modem = Modem::new(&*self.runner, &found.device, protocol);
        let sim = modem.sim().await.sim;
        let reading = if sim == Sim::Ready {
            modem.reading().await
        } else {
            Reading::default()
        };
        if let (Some(iface), Some(before), Some(after)) =
            (&link.interface, start_tid, modem.transaction())
            && after != before
        {
            netifd::set_mbim_transaction(&*self.runner, &iface.name, after).await;
        }
        let (sim_state, tries) = match sim {
            Sim::Ready => (SimState::Ready, None),
            Sim::Pin { tries } => (SimState::Pin, tries),
            Sim::Puk => (SimState::Puk, None),
            Sim::Missing => (SimState::Missing, None),
            Sim::Unknown => (SimState::Unknown, None),
        };
        wire::Modem {
            sim: sim_state,
            tries,
            pin: pin_state(sim, guard.verdict(sim), own_pin),
            busy: false,
            carrier: reading.carrier,
            network: reading.generation.map(|g| generation(g).to_owned()),
            band: reading.band,
            roaming: reading.roaming,
            rsrp: reading.rsrp,
            rsrq: reading.rsrq,
            sinr: reading.sinr,
        }
    }

    /// What the pages ask after a save: keeps `pin` if given, then puts the
    /// saved settings on the modem and connects if it may.
    ///
    /// # Errors
    /// The PIN isn't four to eight digits, or can't be kept.
    pub async fn connect(
        self: Arc<Self>,
        pin: Option<SecretString>,
        confirmed: bool,
    ) -> io::Result<Status>
    where
        R: 'static,
    {
        // a task of its own: a modem that's slow to answer can outlast the
        // page's wait, and an interface that was taken down comes up again
        tokio::spawn(async move { self.connect_now(pin, confirmed).await })
            .await
            .map_err(io::Error::other)?
    }

    async fn connect_now(&self, pin: Option<SecretString>, confirmed: bool) -> io::Result<Status> {
        let guard = self.guard();
        let lock = guard.lock().await?;
        if let Some(pin) = pin {
            if !model::valid_pin(pin.expose()) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            guard.enter(pin)?;
        }
        if let Some(found) = usb::find(&self.root).filter(|f| f.kind.is_modem()) {
            self.start(&guard, &found, confirmed).await;
        }
        drop(lock);
        Ok(self.status().await)
    }

    /// A plug event: the pages' interfaces follow the device, and a modem's
    /// is started, its SIM unlocked first.
    ///
    /// # Errors
    /// The lock can't be taken.
    pub async fn attach(&self) -> io::Result<()> {
        let guard = self.guard();
        let _lock = guard.lock().await?;
        let Some(found) = usb::find(&self.root) else {
            return Ok(());
        };
        netifd::follow(self, &found).await;
        if found.kind.is_modem() {
            self.start(&guard, &found, false).await;
        }
        Ok(())
    }

    /// With the lock held. Leaves alone a connection that's up (but for
    /// roaming), one whose PIN is netifd's to send, and a modem no interface
    /// uses.
    async fn start(&self, guard: &Guard, found: &Found, confirmed: bool) {
        let link = self.link(found).await;
        let Some(interface) = link.interface else {
            return;
        };
        let unlocks = !interface.own_pin && !link.state.up;
        if unlocks {
            netifd::down(&*self.runner, &interface.name).await;
        }
        // only the pages' own: one made in LuCI roams as it always did
        if interface.marked && found.kind == Kind::Qmi {
            Modem::new(&*self.runner, &found.device, Protocol::Qmi)
                .allow_roaming(interface.roaming)
                .await;
        }
        if !unlocks {
            return;
        }
        let protocol = if found.kind == Kind::Qmi {
            Protocol::Qmi
        } else {
            Protocol::Mbim { transaction: None }
        };
        let mut modem = Modem::new(&*self.runner, &found.device, protocol);
        let asked = modem.waking_sim().await;
        guard.unlock(&mut modem, asked, confirmed).await;
        // whatever became of it, netifd says how the connection stands
        netifd::up(&*self.runner, &interface.name).await;
    }
}

const fn generation(g: Generation) -> &'static str {
    match g {
        Generation::G2 => "2G",
        Generation::G3 => "3G",
        Generation::G4 => "4G",
        Generation::G5 => "5G",
    }
}

fn pin_state(sim: Sim, saved: Option<Verdict>, own_pin: bool) -> Pin {
    if own_pin {
        return Pin::Luci;
    }
    match saved {
        None => Pin::Unset,
        Some(Verdict::Sent | Verdict::Refused) => Pin::Refused,
        Some(_) if model::decide(sim, saved, false) == Step::Hold(Hold::LastTry) => Pin::LastTry,
        Some(_) => Pin::Saved,
    }
}
