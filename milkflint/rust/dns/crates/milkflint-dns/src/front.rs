//! The front's role, which runs on Linux alone; here, its files: its
//! settings and the user's own rules, read and checked.
//!
//! The settings file is a control message ([`Config`]) the router's side
//! writes; what is checked here is what the front needs of it beyond its
//! form: at least one port and at most [`LISTENERS_MAX`], no port 0, and
//! protected names in the form the rules are matched in. The user's rules
//! are a file root writes, compiled by `mfdns_build::own_rules`; no file
//! is no rules.
//!
//! The loops that run the role are in [`serve`]; the sockets they wait
//! on, and the front's events and effects on them, in `shell`.

use core::fmt;
use std::path::Path;

use mfdns_build::{OwnRules, own_rules};
use mfdns_ctl::{BlockedWith, Config, CtlError, Flag, Listener, MAX_FRAME, Mode, PREFIX_LEN};
use mfdns_index::{Domain, ExactError};
use mfdns_policy::{Filtering, Switch};
use mfdns_stats::{Keep, Levels};
use mfdns_wire::Ttl;

use crate::run::Failure;

mod bound;
pub(crate) mod serve;
mod shell;

/// The most ports the front listens on: 5470 for the devices that go
/// straight out, and one for each VPN tunnel's (5471-5485).
pub(crate) const LISTENERS_MAX: usize = 16;

/// The longest rules file read: 10,000 rules of the longest name, with
/// room for comments.
const RULES_LIMIT: u64 = 4 * 1024 * 1024;

/// Why settings or rules cannot be used.
#[derive(Debug)]
pub(crate) enum Unusable {
    /// The settings file is not a settings message.
    Settings(CtlError),
    /// No port, or more than [`LISTENERS_MAX`]: how many.
    Listeners(usize),
    /// A port, or a resolver's port, of 0.
    Port,
    /// A protected name that is not a lower-case host name.
    Protected,
    /// Settings read again name other ports than those in use, which are
    /// opened at a start alone.
    PortsChanged,
    /// The user's rules could not be made into a table.
    Rules(ExactError),
    /// The policy file is not a policy message.
    Policies(CtlError),
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Settings(error) => write!(f, "not a settings file: {error}"),
            Self::Listeners(count) => {
                write!(
                    f,
                    "{count} ports: the front listens on 1 to {LISTENERS_MAX}"
                )
            }
            Self::Port => f.write_str("a port of 0"),
            Self::Protected => f.write_str("a protected name that is not a lower-case host name"),
            Self::PortsChanged => {
                f.write_str("other ports than those in use: the front takes its ports at a start")
            }
            Self::Rules(error) => write!(f, "your rules could not be compiled: {error}"),
            Self::Policies(error) => write!(f, "not a policy file: {error}"),
        }
    }
}

/// Settings the front can use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    config: Config,
}

const fn switch(flag: Flag) -> Switch {
    match flag {
        Flag::On => Switch::On,
        Flag::Off => Switch::Off,
    }
}

const fn keep(flag: Flag) -> Keep {
    match flag {
        Flag::On => Keep::On,
        Flag::Off => Keep::Off,
    }
}

impl Settings {
    /// Reads and checks the settings file at `path`.
    pub(crate) fn read(path: &Path) -> Result<Self, Failure> {
        // no longer than the longest control message
        let limit = u64::try_from(PREFIX_LEN.saturating_add(MAX_FRAME)).unwrap_or(u64::MAX);
        let bytes = mfdns_sys::file::read(path, limit)?;
        Self::from_file(&bytes).map_err(Failure::Front)
    }

    /// Checks the bytes of a settings file.
    pub(crate) fn from_file(bytes: &[u8]) -> Result<Self, Unusable> {
        let config = mfdns_ctl::body(bytes)
            .and_then(Config::decode)
            .map_err(Unusable::Settings)?;
        let ports = config.listeners.len();
        if !(1..=LISTENERS_MAX).contains(&ports) {
            return Err(Unusable::Listeners(ports));
        }
        if config
            .listeners
            .iter()
            .any(|listener| listener.port == 0 || listener.upstream == 0)
        {
            return Err(Unusable::Port);
        }
        if config
            .protected
            .iter()
            .any(|name| Domain::new(name).is_err())
        {
            return Err(Unusable::Protected);
        }
        Ok(Self { config })
    }

    /// The ports, in the order the front numbers them.
    pub(crate) fn listeners(&self) -> &[Listener] {
        &self.config.listeners
    }

    /// Which statistics are kept.
    pub(crate) const fn levels(&self) -> Levels {
        Levels {
            hourly: keep(self.config.hourly),
            names: keep(self.config.names),
            recent: keep(self.config.recent),
        }
    }

    /// The protected names, as the policy matches them.
    pub(crate) fn protected(&self) -> Vec<Domain<'_>> {
        // each was checked to be one when the settings were read
        self.config
            .protected
            .iter()
            .filter_map(|name| Domain::new(name).ok())
            .collect()
    }

    /// What the policy decides by, with `protected` from
    /// [`Settings::protected`].
    pub(crate) const fn policy<'a>(
        &self,
        protected: &'a [Domain<'a>],
    ) -> mfdns_policy::Settings<'a> {
        mfdns_policy::Settings {
            mode: match self.config.mode {
                Mode::Block => mfdns_policy::Mode::Block,
                Mode::Observe => mfdns_policy::Mode::Observe,
            },
            filtering: Filtering::On,
            blocked_with: match self.config.blocked_with {
                BlockedWith::NullAddress => mfdns_policy::BlockedWith::NullAddress,
                BlockedWith::NxDomain => mfdns_policy::BlockedWith::NxDomain,
            },
            ttl: Ttl::from_secs(self.config.ttl),
            keep_browsers: switch(self.config.keep_browsers),
            private_relay_off: switch(self.config.private_relay_off),
            protected,
        }
    }
}

/// Reads and compiles the user's rules at `path`. No file is no rules.
pub(crate) fn read_rules(path: &Path) -> Result<OwnRules, Failure> {
    let text = match mfdns_sys::file::read(path, RULES_LIMIT) {
        Ok(text) => text,
        Err(mfdns_sys::Error::File { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            Vec::new()
        }
        Err(error) => return Err(Failure::System(error)),
    };
    own_rules(&text).map_err(|error| Failure::Front(Unusable::Rules(error)))
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::shadow_unrelated,
        reason = "a test goes through its cases one after another under the same names"
    )]

    use mfdns_ctl::Listener;

    use super::*;

    fn config() -> Config {
        Config {
            mode: Mode::Observe,
            blocked_with: BlockedWith::NxDomain,
            ttl: 30,
            keep_browsers: Flag::Off,
            private_relay_off: Flag::On,
            hourly: Flag::On,
            names: Flag::Off,
            recent: Flag::On,
            protected: vec![b"lan".to_vec(), b"router.lan".to_vec()],
            listeners: vec![
                Listener {
                    port: 5470,
                    upstream: 53,
                },
                Listener {
                    port: 5471,
                    upstream: 5455,
                },
            ],
        }
    }

    fn checked(config: &Config) -> Result<Settings, String> {
        Settings::from_file(&config.encode()).map_err(|error| error.to_string())
    }

    #[test]
    fn settings_become_the_policys_and_the_statistics() {
        let settings = checked(&config()).unwrap();
        assert_eq!(settings.listeners(), config().listeners);
        assert_eq!(
            settings.levels(),
            Levels {
                hourly: Keep::On,
                names: Keep::Off,
                recent: Keep::On,
            }
        );
        let protected = settings.protected();
        assert_eq!(
            protected
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["lan", "router.lan"]
        );
        let policy = settings.policy(&protected);
        assert_eq!(policy.mode, mfdns_policy::Mode::Observe);
        assert_eq!(policy.filtering, Filtering::On);
        assert_eq!(policy.blocked_with, mfdns_policy::BlockedWith::NxDomain);
        assert_eq!(policy.ttl, Ttl::from_secs(30));
        assert_eq!(
            (policy.keep_browsers, policy.private_relay_off),
            (Switch::Off, Switch::On)
        );
        assert_eq!(policy.protected, protected.as_slice());

        // and the other way round
        let other = Config {
            mode: Mode::Block,
            blocked_with: BlockedWith::NullAddress,
            keep_browsers: Flag::On,
            private_relay_off: Flag::Off,
            hourly: Flag::Off,
            names: Flag::On,
            recent: Flag::Off,
            protected: vec![],
            ..config()
        };
        let settings = checked(&other).unwrap();
        let policy = settings.policy(&[]);
        assert_eq!(
            (policy.mode, policy.blocked_with),
            (
                mfdns_policy::Mode::Block,
                mfdns_policy::BlockedWith::NullAddress
            )
        );
        assert_eq!(
            (policy.keep_browsers, policy.private_relay_off),
            (Switch::On, Switch::Off)
        );
        assert_eq!(
            settings.levels(),
            Levels {
                hourly: Keep::Off,
                names: Keep::On,
                recent: Keep::Off,
            }
        );
    }

    #[test]
    fn settings_the_front_cannot_use() {
        let mut no_ports = config();
        no_ports.listeners.clear();
        let mut too_many = config();
        too_many.listeners = (0..17)
            .map(|offset| Listener {
                port: 5470 + offset,
                upstream: 53,
            })
            .collect();
        let mut port_zero = config();
        port_zero.listeners[1].port = 0;
        let mut upstream_zero = config();
        upstream_zero.listeners[0].upstream = 0;
        let mut upper_case = config();
        upper_case.protected.push(b"Router.lan".to_vec());
        let mut empty_name = config();
        empty_name.protected.push(Vec::new());
        let cases = [
            (no_ports, "0 ports: the front listens on 1 to 16"),
            (too_many, "17 ports: the front listens on 1 to 16"),
            (port_zero, "a port of 0"),
            (upstream_zero, "a port of 0"),
            (
                upper_case,
                "a protected name that is not a lower-case host name",
            ),
            (
                empty_name,
                "a protected name that is not a lower-case host name",
            ),
        ];
        for (config, expected) in cases {
            assert_eq!(checked(&config), Err(expected.to_owned()));
        }
        // sixteen ports are fine
        let mut sixteen = config();
        sixteen.listeners = (0..16)
            .map(|offset| Listener {
                port: 5470 + offset,
                upstream: 53,
            })
            .collect();
        assert!(checked(&sixteen).is_ok());

        // and what is not a settings message at all
        let mut frame = config().encode();
        let _: Option<u8> = frame.pop();
        assert_eq!(
            Settings::from_file(&frame).map_err(|error| error.to_string()),
            Err("not a settings file: the message ends inside a field".to_owned())
        );
        let ping = mfdns_ctl::Request::Ping.encode();
        assert!(matches!(
            Settings::from_file(&ping),
            Err(Unusable::Settings(CtlError::Kind(1)))
        ));
    }

    #[test]
    fn the_users_rules_and_no_file_of_them() {
        let missing = std::env::temp_dir().join("milkflint-dns-no-such-rules");
        let rules = read_rules(&missing).unwrap();
        assert_eq!((rules.report.lines, rules.report.rules), (0, 0));
        assert_eq!(rules.table, own_rules(b"").unwrap().table);
        // a directory is not a file of rules: that is a failure, not none
        let directory = std::env::temp_dir();
        assert!(matches!(read_rules(&directory), Err(Failure::System(_))));
    }
}
