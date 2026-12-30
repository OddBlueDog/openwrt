//! The router's radios: their numbers, what `iw` says of their channels,
//! and the kernel's Wi-Fi as the scans use it.

use std::io;
use std::time::Duration;

use milkflint_core::names;
use milkflint_sys::nl80211::{Bss, IFTYPE_AP, IfaceInfo, Nl80211};
use milkflint_sys::{Cmd, Host, Root, Runner};
use serde::Serialize;

/// The number nl80211 has for the radio `phy`; `None` for one that isn't
/// there.
pub(crate) fn number(root: &Root, phy: &str) -> Option<u32> {
    if !names::is_phy(phy) {
        return None;
    }
    let index = root.read_line(format!("/sys/class/ieee80211/{phy}/index"))?;
    index.parse().ok()
}

/// What `iw` writes for `args`, nothing when it can't.
pub(crate) async fn iw(host: &Host<impl Runner>, args: &[&str]) -> String {
    let cmd = Cmd::new("/usr/sbin/iw")
        .args(args)
        .timeout(Duration::from_secs(10));
    host.run(cmd)
        .await
        .map_or_else(String::new, |o| o.stdout_text())
}

/// A channel's line in `iw phy`'s lists, `* 5260.0 MHz [52] …`: its MHz,
/// its number, and the rest of the line.
fn channel(line: &str) -> Option<(i64, i64, &str)> {
    let (mhz, rest) = line.trim_start().strip_prefix("* ")?.split_once(" MHz [")?;
    let (number, rest) = rest.split_once(']')?;
    let whole = mhz.split_once('.').map_or(mhz, |(whole, _)| whole);
    Some((whole.parse().ok()?, number.parse().ok()?, rest))
}

/// The MHz of the channels `iw phy <phy> info` marks as radar's.
pub fn radar_mhz(info: &str) -> Vec<i64> {
    info.lines()
        .filter_map(channel)
        .filter(|(_, _, rest)| rest.contains("(radar detection)"))
        .map(|(mhz, _, _)| mhz)
        .collect()
}

/// A radar channel, as `iw phy <phy> channels` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RadarChannel {
    /// Its frequency.
    pub mhz: i64,
    /// Its number.
    pub channel: i64,
    /// `usable`, `available` or `unavailable`.
    pub state: String,
    /// For how long, s; `None` when `iw` doesn't say.
    pub for_s: Option<i64>,
    /// How long the radio listens before it uses the channel, ms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cac_ms: Option<i64>,
}

/// The radar channels in `iw phy <phy> channels`.
pub fn radar_channels(channels: &str) -> Vec<RadarChannel> {
    let mut out: Vec<RadarChannel> = Vec::new();
    let mut at = None;
    for line in channels.lines().map(str::trim) {
        if let Some((mhz, number, _)) = channel(line) {
            at = Some((mhz, number));
        } else if let Some((mhz, channel)) = at {
            if let Some(state) = line.strip_prefix("DFS state: ") {
                let (state, since) = state.split_once(' ').unwrap_or((state, ""));
                out.push(RadarChannel {
                    mhz,
                    channel,
                    state: state.to_owned(),
                    for_s: between(since, "(for ", " sec)"),
                    cac_ms: None,
                });
            } else if let Some(last) = out.last_mut().filter(|c| c.channel == channel)
                && let Some(ms) = between(line, "DFS CAC time: ", " ms")
            {
                last.cac_ms = Some(ms);
            }
        }
    }
    out
}

/// The number that is all there is between `before` and `after`.
fn between(text: &str, before: &str, after: &str) -> Option<i64> {
    text.strip_prefix(before)?.strip_suffix(after)?.parse().ok()
}

/// What the scans ask of the kernel's Wi-Fi ([`Nl80211`] on the router).
pub(crate) trait Kernel: Send + Sync {
    fn interfaces(&mut self) -> io::Result<Vec<IfaceInfo>>;
    fn add(&mut self, wiphy: u32, ifname: &str, iftype: u32) -> io::Result<()>;
    fn remove(&mut self, ifindex: u32) -> io::Result<()>;
    /// Tunes a monitor: the primary channel and the centre (MHz), with `enum
    /// nl80211_chan_width` between them.
    fn tune(&mut self, ifindex: u32, freq: u32, width: u32, center: u32) -> io::Result<()>;
    fn trigger_scan(&mut self, ifindex: u32, flags: u32) -> io::Result<()>;
    fn scan_results(&mut self, ifindex: u32) -> io::Result<Vec<Bss>>;
}

impl Kernel for Nl80211 {
    fn interfaces(&mut self) -> io::Result<Vec<IfaceInfo>> {
        Self::interfaces(self)
    }

    fn add(&mut self, wiphy: u32, ifname: &str, iftype: u32) -> io::Result<()> {
        self.new_interface(wiphy, ifname, iftype)
    }

    fn remove(&mut self, ifindex: u32) -> io::Result<()> {
        self.del_interface(ifindex)
    }

    fn tune(&mut self, ifindex: u32, freq: u32, width: u32, center: u32) -> io::Result<()> {
        self.set_channel(ifindex, freq, width, center)
    }

    fn trigger_scan(&mut self, ifindex: u32, flags: u32) -> io::Result<()> {
        Self::trigger_scan(self, ifindex, flags)
    }

    fn scan_results(&mut self, ifindex: u32) -> io::Result<Vec<Bss>> {
        Self::scan_results(self, ifindex)
    }
}

/// An access point is there on the radio numbered `wiphy`.
pub(crate) fn has_access_point(nl: &mut impl Kernel, wiphy: Option<u32>) -> bool {
    wiphy.is_some()
        && nl
            .interfaces()
            .unwrap_or_default()
            .iter()
            .any(|i| i.wiphy == wiphy && i.iftype == Some(IFTYPE_AP))
}

#[cfg(test)]
mod tests {
    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use proptest::prelude::*;
    use serde_json::json;

    use super::*;

    const CHANNELS: &str = "Band 2:\n\tFrequencies:\n\t* 5180 MHz [36] \n\t  Maximum TX power: 23.0 dBm\n\t* 5260 MHz [52] \n\t  Radar detection\n\t  DFS state: usable (for 2794 sec)\n\t  DFS CAC time: 60000 ms\n\t* 5280 MHz [56]\n\t  DFS state: available\n\t* 5745 MHz [149]\n\t  DFS CAC time: 1 ms\n";

    #[test]
    fn radar_channels_and_their_state() {
        assert_eq!(
            serde_json::to_value(radar_channels(CHANNELS)).unwrap(),
            json!([
                { "mhz": 5260, "channel": 52, "state": "usable", "for_s": 2794, "cac_ms": 60000 },
                { "mhz": 5280, "channel": 56, "state": "available", "for_s": null }
            ])
        );
        // a state before any channel is nobody's
        assert_eq!(radar_channels("DFS state: usable\n"), []);
    }

    #[test]
    fn radar_frequencies() {
        let info = "\t\t\t* 5180.0 MHz [36] (23.0 dBm)\n\t\t\t* 5260.0 MHz [52] (20.0 dBm) (radar detection)\n\t\t\t* 5500 MHz [100] (radar detection)\n\t\t\t* 5500 MHz [x] (radar detection)\n";
        assert_eq!(radar_mhz(info), [5260, 5500]);
    }

    #[tokio::test]
    async fn radios_and_what_iw_says() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        root.mkdir_all("/sys/class/ieee80211/phy1");
        root.write_atomic("/sys/class/ieee80211/phy1/index", b"1\n", 0o644)
            .unwrap();
        assert_eq!(number(&root, "phy1"), Some(1));
        assert_eq!(number(&root, "phy0"), None);
        assert_eq!(number(&root, "../ieee80211/phy1"), None);

        let runner = FakeRunner::new().answer("/usr/sbin/iw phy phy1 info", Output::ok("x"));
        let host = Host::new(root, runner, FakeClock::new(0));
        assert_eq!(iw(&host, &["phy", "phy1", "info"]).await, "x");
        assert_eq!(iw(&host, &["phy", "phy1", "info"]).await, "");
    }

    #[test]
    fn no_wifi_in_the_kernel_is_an_error_for_each_thing_asked() {
        // off the router there's none
        let mut nl = Nl80211::new();
        let nl: &mut dyn Kernel = &mut nl;
        assert!(nl.interfaces().is_err());
        assert!(nl.add(0, "radarscan0", 6).is_err());
        assert!(nl.remove(u32::MAX).is_err());
        assert!(nl.tune(u32::MAX, 5260, 1, 5260).is_err());
        assert!(nl.trigger_scan(u32::MAX, 0).is_err());
        assert!(nl.scan_results(u32::MAX).is_err());
        assert!(!has_access_point(&mut Nl80211::new(), Some(0)));
    }

    proptest! {
        #[test]
        fn any_text_never_panics(text in "[ -~\t\n]{0,200}") {
            let _ = (radar_mhz(&text), radar_channels(&text));
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::fmt;
    use std::sync::{Arc, Mutex, MutexGuard};

    use milkflint_core::lock;
    use milkflint_sys::{Lines, Output, RawLines};

    use super::*;

    /// A router's 5 GHz radio (`phy1`, wiphy 1) with its programs and its
    /// kernel, for tests: `wifi down` and `wifi up` take its access point
    /// away and bring it back.
    #[derive(Clone)]
    pub(crate) struct FakeRadio(Arc<Mutex<Air>>);

    /// Sees each thing asked before it's done, and may change anything.
    type Hook = Box<dyn FnMut(&str, &mut Air) + Send>;

    pub(crate) struct Air {
        pub ifaces: Vec<IfaceInfo>,
        /// What a scan heard.
        pub heard: Vec<Bss>,
        /// `iw phy … channels`.
        pub channels: String,
        /// What can't be done, by how it starts: a program's exit status, or
        /// the kernel's error.
        pub refused: Vec<(&'static str, i32)>,
        /// Everything asked of the kernel, and every program run.
        pub asked: Vec<String>,
        pub hook: Option<Hook>,
    }

    impl fmt::Debug for FakeRadio {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("FakeRadio")
        }
    }

    pub(crate) fn access_point() -> IfaceInfo {
        IfaceInfo {
            ifindex: Some(7),
            ifname: Some("phy1-ap0".to_owned()),
            iftype: Some(IFTYPE_AP),
            wiphy: Some(1),
            mac: Some([2, 0, 0, 0, 0xee, 0]),
            wiphy_freq: Some(5180),
            channel_width: Some(3),
            center_freq1: Some(5210),
            ssid: Some("Home".to_owned()),
        }
    }

    impl FakeRadio {
        pub(crate) fn new() -> Self {
            Self(Arc::new(Mutex::new(Air {
                ifaces: vec![access_point()],
                heard: Vec::new(),
                channels: String::new(),
                refused: Vec::new(),
                asked: Vec::new(),
                hook: None,
            })))
        }

        pub(crate) fn air(&self) -> MutexGuard<'_, Air> {
            lock(&self.0)
        }

        pub(crate) fn on(&self, hook: impl FnMut(&str, &mut Air) + Send + 'static) {
            self.air().hook = Some(Box::new(hook));
        }

        /// The error to give for `line`, 0 for none.
        fn ask(&self, line: String) -> (i32, MutexGuard<'_, Air>) {
            let mut air = self.air();
            if let Some(mut hook) = air.hook.take() {
                hook(&line, &mut air);
                air.hook = Some(hook);
            }
            let refused = air.refused.iter().find(|(what, _)| line.starts_with(what));
            let error = refused.map_or(0, |(_, error)| *error);
            air.asked.push(line);
            (error, air)
        }

        fn kernel(&self, line: String) -> io::Result<MutexGuard<'_, Air>> {
            match self.ask(line) {
                (0, air) => Ok(air),
                (errno, _) => Err(io::Error::from_raw_os_error(errno)),
            }
        }
    }

    impl Kernel for FakeRadio {
        fn interfaces(&mut self) -> io::Result<Vec<IfaceInfo>> {
            Ok(self.air().ifaces.clone())
        }

        fn add(&mut self, wiphy: u32, ifname: &str, iftype: u32) -> io::Result<()> {
            self.kernel(format!("add {ifname}"))?
                .ifaces
                .push(IfaceInfo {
                    ifindex: Some(9),
                    ifname: Some(ifname.to_owned()),
                    iftype: Some(iftype),
                    wiphy: Some(wiphy),
                    ..IfaceInfo::default()
                });
            Ok(())
        }

        fn remove(&mut self, ifindex: u32) -> io::Result<()> {
            self.kernel(format!("remove {ifindex}"))?
                .ifaces
                .retain(|i| i.ifindex != Some(ifindex));
            Ok(())
        }

        fn tune(&mut self, ifindex: u32, freq: u32, width: u32, center: u32) -> io::Result<()> {
            let line = format!("tune {ifindex} {freq} {width} {center}");
            let tuned = |i: &mut IfaceInfo| {
                if i.ifindex == Some(ifindex) {
                    i.wiphy_freq = Some(freq);
                }
            };
            self.kernel(line)?.ifaces.iter_mut().for_each(tuned);
            Ok(())
        }

        fn trigger_scan(&mut self, ifindex: u32, flags: u32) -> io::Result<()> {
            self.kernel(format!("scan {ifindex} {flags}")).map(drop)
        }

        fn scan_results(&mut self, ifindex: u32) -> io::Result<Vec<Bss>> {
            Ok(self.kernel(format!("results {ifindex}"))?.heard.clone())
        }
    }

    impl Runner for FakeRadio {
        fn run(&self, cmd: Cmd) -> impl Future<Output = io::Result<Output>> + Send {
            let line = cmd.display();
            let (status, mut air) = self.ask(line.clone());
            let answer = if status != 0 {
                Output::failed(status, "")
            } else if line.starts_with("/usr/sbin/iw") {
                Output::ok(air.channels.clone())
            } else {
                if line.starts_with("/sbin/wifi down") {
                    air.ifaces.clear();
                } else if line.starts_with("/sbin/wifi up") {
                    air.ifaces.push(access_point());
                }
                Output::ok("")
            };
            std::future::ready(Ok(answer))
        }

        fn start(&self, cmd: Cmd) -> io::Result<()> {
            self.kernel(cmd.display()).map(drop)
        }

        fn lines(&self, _: Cmd) -> io::Result<Lines> {
            Err(io::ErrorKind::Unsupported.into())
        }

        fn raw_lines(&self, _: Cmd) -> io::Result<RawLines> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}
