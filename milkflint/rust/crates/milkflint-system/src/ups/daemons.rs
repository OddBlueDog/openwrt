//! A UPS read through a program that has it already.
//!
//! That's apcupsd's network service or NUT's upsd, on this router: for a UPS whose protocol only
//! they speak, and because NUT takes the UPS it reads from the kernel, so
//! it isn't there to be read twice. Both answer a short question over TCP
//! with lines of text.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use milkflint_sys::Root;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use super::model::Reading;
use super::wire::Source;

/// How long one gets to answer.
const WITHIN: Duration = Duration::from_secs(3);
/// The longest answer taken (apcupsd's is 1 KB, NUT's 3 KB).
const MAX_ANSWER: u64 = 64 * 1024;

/// What a program says of its UPS.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Its maker and model.
    pub name: String,
    pub serial: String,
    /// `None` while the program itself has lost the UPS.
    pub reading: Option<Reading>,
}

/// Which language a program speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Protocol {
    Apcupsd,
    Nut,
}

/// One of the programs, and where it listens.
#[derive(Debug, Clone, Copy)]
pub struct Daemon {
    source: Source,
    /// Its init, there when it's installed.
    init: &'static str,
    at: SocketAddr,
    protocol: Protocol,
}

impl Daemon {
    pub const fn apcupsd(at: SocketAddr) -> Self {
        Self {
            source: Source::Apcupsd,
            init: "/etc/init.d/apcupsd",
            at,
            protocol: Protocol::Apcupsd,
        }
    }

    pub const fn nut(at: SocketAddr) -> Self {
        Self {
            source: Source::Nut,
            init: "/etc/init.d/nut-server",
            at,
            protocol: Protocol::Nut,
        }
    }

    /// Both, at the ports they have unless told otherwise.
    pub fn on_router() -> [Self; 2] {
        let at = |port| SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        [Self::apcupsd(at(3551)), Self::nut(at(3493))]
    }

    pub const fn source(&self) -> Source {
        self.source
    }

    pub fn installed(&self, root: &Root) -> bool {
        root.exists(self.init)
    }

    /// Asks it for its UPS.
    ///
    /// # Errors
    /// It isn't running, has no UPS, or doesn't answer in time.
    pub async fn read(&self) -> io::Result<Report> {
        tokio::time::timeout(WITHIN, async {
            let mut stream = TcpStream::connect(self.at).await?;
            match self.protocol {
                Protocol::Apcupsd => apcupsd(&mut stream).await,
                Protocol::Nut => nut(&mut stream).await,
            }
        })
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
    }
}

/// apcupsd's: each message is its length in two bytes, then its text; an
/// empty one ends the answer.
async fn apcupsd(stream: &mut TcpStream) -> io::Result<Report> {
    stream.write_all(b"\x00\x06status").await?;
    let mut answer = stream.take(MAX_ANSWER);
    let mut text = Vec::new();
    loop {
        let length = usize::from(answer.read_u16().await?);
        if length == 0 {
            return Ok(from_apcupsd(&String::from_utf8_lossy(&text)));
        }
        let start = text.len();
        text.resize(start.saturating_add(length), 0);
        let _: usize = answer
            .read_exact(text.get_mut(start..).unwrap_or_default())
            .await?;
    }
}

/// NUT's: a line for each question; a list ends with `END LIST …`.
async fn nut(stream: &mut TcpStream) -> io::Result<Report> {
    let list = ask_nut(stream, "UPS").await?;
    let name = list
        .lines()
        .find_map(|l| l.strip_prefix("UPS ")?.split(' ').next())
        // it goes back into a question: a plain word only
        .filter(|n| {
            n.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
        .ok_or(io::ErrorKind::NotFound)?;
    Ok(from_nut(&ask_nut(stream, &format!("VAR {name}")).await?))
}

async fn ask_nut(stream: &mut TcpStream, what: &str) -> io::Result<String> {
    stream
        .write_all(format!("LIST {what}\n").as_bytes())
        .await?;
    let mut answer = stream.take(MAX_ANSWER);
    let mut text = Vec::new();
    loop {
        if answer.read_buf(&mut text).await? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if text.starts_with(b"ERR ") {
            return Err(io::ErrorKind::NotFound.into());
        }
        let so_far = String::from_utf8_lossy(&text);
        if so_far.ends_with('\n') && so_far.contains("END LIST ") {
            return Ok(so_far.into_owned());
        }
    }
}

/// The number at the start of `15.0 Percent`, times ten to the `digits`,
/// without what's left of it.
fn number(text: &str, digits: usize) -> Option<u32> {
    let text = text.split_whitespace().next()?;
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    let digits_only = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !digits_only(whole) || !digits_only(part) {
        return None;
    }
    let part = part.get(..digits.min(part.len()))?;
    format!("{whole}{part:0<digits$}").parse().ok()
}

fn percent(text: &str) -> Option<u8> {
    number(text, 0)
        .and_then(|n| u8::try_from(n).ok())
        .filter(|p| *p <= 100)
}

/// How the mains are, by a status with a word for them there and one for them
/// gone. With neither (the program is starting) it's not known, which isn't
/// the end of a power cut.
fn mains(there: bool, gone: bool) -> Option<bool> {
    (there || gone).then_some(!gone)
}

/// apcupsd's answer: `KEY      : value` lines.
pub fn from_apcupsd(text: &str) -> Report {
    let get = |key: &str| {
        text.lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim())
    };
    let status = get("STATUS").unwrap_or_default();
    let is = |word: &str| status.split_whitespace().any(|w| w == word);
    // that's its whole status when it ends for want of power
    let ending = is("SHUTTING");
    let reading = (!status.is_empty() && !is("COMMLOST")).then(|| Reading {
        mains: mains(is("ONLINE"), is("ONBATT") || ending),
        low: is("LOWBATT") || ending,
        replace: is("REPLACEBATT"),
        overload: is("OVERLOAD"),
        charge: get("BCHARGE").and_then(percent),
        // minutes, to a tenth
        runtime: get("TIMELEFT")
            .and_then(|t| number(t, 1))
            .map(|tenths| tenths.saturating_mul(6)),
        load: get("LOADPCT")
            .and_then(|l| number(l, 0))
            .and_then(|l| u16::try_from(l).ok()),
        nominal_watts: get("NOMPOWER").and_then(|w| number(w, 0)),
        input_volts: get("LINEV").and_then(|v| number(v, 1)),
        battery_volts: get("BATTV").and_then(|v| number(v, 1)),
        ..Reading::default()
    });
    Report {
        name: get("MODEL").unwrap_or_default().to_owned(),
        serial: get("SERIALNO").unwrap_or_default().to_owned(),
        reading,
    }
}

/// NUT's answer: `VAR <ups> <variable> "<value>"` lines.
pub fn from_nut(text: &str) -> Report {
    let get = |variable: &str| {
        text.lines().find_map(|l| {
            let (name, value) = l.strip_prefix("VAR ")?.split_once(' ')?.1.split_once(' ')?;
            (name == variable).then(|| value.trim_matches('"').trim())
        })
    };
    let status = get("ups.status").unwrap_or_default();
    let is = |word: &str| status.split_whitespace().any(|w| w == word);
    let reading = (!status.is_empty() && !is("OFF")).then(|| Reading {
        mains: mains(is("OL"), is("OB")),
        charging: Some(is("CHRG")),
        // no word of it: only what `mains` says counts
        discharging: is("DISCHRG").then_some(true),
        low: is("LB") || is("FSD"),
        replace: is("RB"),
        overload: is("OVER"),
        charge: get("battery.charge").and_then(percent),
        runtime: get("battery.runtime").and_then(|s| number(s, 0)),
        load: get("ups.load")
            .and_then(|l| number(l, 0))
            .and_then(|l| u16::try_from(l).ok()),
        nominal_watts: get("ups.realpower.nominal").and_then(|w| number(w, 0)),
        input_volts: get("input.voltage").and_then(|v| number(v, 1)),
        battery_volts: get("battery.voltage").and_then(|v| number(v, 1)),
    });
    let name = [get("ups.mfr"), get("ups.model")]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    Report {
        name,
        serial: get("ups.serial").unwrap_or_default().to_owned(),
        reading,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    /// A program that answers each question with the next of `answers`.
    async fn serve(answers: &'static [&'static [u8]]) -> SocketAddr {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let at = listener.local_addr().unwrap();
        drop(tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            for answer in answers {
                let mut question = [0; 64];
                let _: usize = stream.read(&mut question).await.unwrap();
                // in two parts, as TCP may give them
                let (a, b) = answer.split_at(answer.len() / 2);
                stream.write_all(a).await.unwrap();
                stream.flush().await.unwrap();
                tokio::time::sleep(Duration::from_millis(5)).await;
                stream.write_all(b).await.unwrap();
            }
        }));
        at
    }

    #[tokio::test]
    async fn over_apcupsds_socket() {
        let at = serve(&[b"\x00\x0fMODEL    : ES \n\x00\x13STATUS   : ONLINE \n\x00\x00"]).await;
        let r = Daemon::apcupsd(at).read().await.unwrap();
        assert_eq!(r.name, "ES");
        assert_eq!(r.reading.unwrap().mains, Some(true));
        // it ends in the middle of its answer
        let cut_short = serve(&[b"\x00\x0fMODEL"]).await;
        assert!(Daemon::apcupsd(cut_short).read().await.is_err());
    }

    #[tokio::test]
    async fn over_nuts_socket() {
        let at = serve(&[
            b"BEGIN LIST UPS\nUPS qnapups \"The UPS\"\nEND LIST UPS\n",
            b"BEGIN LIST VAR qnapups\nVAR qnapups ups.status \"OB DISCHRG\"\nEND LIST VAR qnapups\n",
        ])
        .await;
        let r = Daemon::nut(at).read().await.unwrap();
        assert!(r.reading.unwrap().on_battery());
        let bad: [&'static [&'static [u8]]; 4] = [
            &[b"BEGIN LIST UPS\nEND LIST UPS\n"],
            &[b"BEGIN LIST UPS\nUPS a;b \"x\"\nEND LIST UPS\n"],
            &[b"ERR ACCESS-DENIED\n"],
            &[b"BEGIN LIST"],
        ];
        for answers in bad {
            assert!(Daemon::nut(serve(answers).await).read().await.is_err());
        }
    }

    #[tokio::test]
    async fn one_that_isnt_running() {
        let at = {
            let gone = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            gone.local_addr().unwrap()
        };
        assert!(Daemon::nut(at).read().await.is_err());
    }

    #[test]
    fn numbers() {
        assert_eq!(number("100.0 Percent", 0), Some(100));
        assert_eq!(number("13.57 Volts", 1), Some(135));
        assert_eq!(number("230", 1), Some(2300));
        assert_eq!(number("7.", 2), Some(700));
        for bad in ["", "N/A", "-1", ".5", "1e3", "99999999999"] {
            assert_eq!(number(bad, 0), None, "{bad:?}");
        }
        assert_eq!(percent("101"), None);
    }

    #[test]
    fn apcupsd_on_battery() {
        let r = from_apcupsd(
            "APC      : 001,036,0869\nDATE     : 2026-12-21 22:46:14 +0000  \n\
             MODEL    : Back-UPS ES 700G \nSTATUS   : ONBATT LOWBATT \n\
             LINEV    : 0.0 Volts\nLOADPCT  : 12.0 Percent\nBCHARGE  : 9.0 Percent\n\
             TIMELEFT : 2.5 Minutes\nBATTV    : 12.1 Volts\nSERIALNO : 5B0000T00000  \n\
             NOMPOWER : 405 Watts\nEND APC  : 2026-12-21 22:46:20 +0000  \n",
        );
        assert_eq!(r.name, "Back-UPS ES 700G");
        assert_eq!(r.serial, "5B0000T00000");
        assert_eq!(
            r.reading,
            Some(Reading {
                mains: Some(false),
                low: true,
                charge: Some(9),
                runtime: Some(150),
                load: Some(12),
                nominal_watts: Some(405),
                input_volts: Some(0),
                battery_volts: Some(121),
                ..Reading::default()
            })
        );
    }

    #[test]
    fn apcupsd_without_its_ups() {
        assert_eq!(from_apcupsd("STATUS   : COMMLOST \n").reading, None);
        assert_eq!(from_apcupsd("").reading, None);
    }

    /// Either program starting, or apcupsd switching the router off: the
    /// drives a low battery unmounted mustn't come back for it.
    #[test]
    fn a_status_that_doesnt_say_how_the_mains_are() {
        for status in ["WAIT", "ALARM", "LB"] {
            let r = from_nut(&format!("VAR ups ups.status \"{status}\"\n"));
            assert!(!r.reading.unwrap().knows_power(), "{status}");
        }
        for (status, on_battery) in [("OL BYPASS", false), ("ALARM OB", true), ("DISCHRG", true)] {
            let r = from_nut(&format!("VAR ups ups.status \"{status}\"\n"));
            let r = r.reading.unwrap();
            assert!(r.knows_power(), "{status}");
            assert_eq!(r.on_battery(), on_battery, "{status}");
        }
        let apcupsd = |status: &str| from_apcupsd(&format!("STATUS   : {status} \n")).reading;
        assert!(!apcupsd("NOBATT").unwrap().knows_power());
        assert!(!apcupsd("CAL TRIM ONLINE").unwrap().on_battery());
        let ending = apcupsd("SHUTTING DOWN").unwrap();
        assert!(ending.on_battery() && ending.low);
    }

    #[tokio::test(start_paused = true)]
    async fn one_that_never_answers() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let read = Daemon::nut(listener.local_addr().unwrap()).read().await;
        assert_eq!(read.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn nut_on_the_mains() {
        let r = from_nut(
            "BEGIN LIST VAR ups\nVAR ups battery.charge \"100\"\nVAR ups battery.runtime \"1860\"\n\
             VAR ups battery.voltage \"27.30\"\nVAR ups input.voltage \"232.0\"\n\
             VAR ups ups.load \"8\"\nVAR ups ups.mfr \"CPS\"\nVAR ups ups.model \"CP1500EPFCLCD\"\n\
             VAR ups ups.realpower.nominal \"900\"\nVAR ups ups.status \"OL CHRG RB\"\nEND LIST VAR ups\n",
        );
        assert_eq!(r.name, "CPS CP1500EPFCLCD");
        assert_eq!(r.serial, "");
        assert_eq!(
            r.reading,
            Some(Reading {
                mains: Some(true),
                charging: Some(true),
                replace: true,
                charge: Some(100),
                runtime: Some(1860),
                load: Some(8),
                nominal_watts: Some(900),
                input_volts: Some(2320),
                battery_volts: Some(273),
                ..Reading::default()
            })
        );
        assert_eq!(from_nut("VAR ups ups.model \"X\"\n").reading, None);
    }
}
