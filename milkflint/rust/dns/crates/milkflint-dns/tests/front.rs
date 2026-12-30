//! The front as it runs on the router: the program itself on real
//! sockets on loopback, with a resolver of the test's own behind it
//! (UDP, TCP, EDNS, truncation, packet information; no wake-ups when
//! idle).
//!
//! Packets are made and read with `simple-dns`, a DNS library that shares
//! no code with the front's. The tests of packet information need the
//! addresses `dev/linux-run` puts on loopback (`fd53::1`, `fd53::2`,
//! `fe80::1`, `fe80::2`); check.sh runs these tests in that container.
//!
//! `loopback_latency` is a measurement, not a check run with the others:
//! `dev/router-loopback` runs it on the router, with `MILKFLINT_DNS`
//! naming where the program was copied to there.

#![cfg(test)]
#![cfg(target_os = "linux")]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write the front's files, read its log and /proc, time it and read the environment"
)]
#![expect(
    clippy::shadow_unrelated,
    reason = "a test goes through its cases one after another under the same names"
)]
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the test adds up ports, times and counts it chose itself"
)]

use core::fmt::Write as _;
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};
use core::time::Duration;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, UdpSocket};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::Instant;

use mfdns_ctl::{BlockedWith, Config, Flag, Listener, Mode, Refusal, Request, Response, frame_len};
use mfdns_ctl::{Client, Policies, Profile, Restrict, Whom};
use simple_dns::rdata::{A, CNAME, OPT, RData};
use simple_dns::{CLASS, Name, Packet, PacketFlag, QCLASS, QTYPE, Question, ResourceRecord};
// the package's own dependencies, which this test has no use for
use {
    mfdns_build as _, mfdns_fetch as _, mfdns_front as _, mfdns_index as _, mfdns_policy as _,
    mfdns_rules as _, mfdns_stats as _, mfdns_sys as _, mfdns_wire as _,
};

const TYPE_A: u16 = 1;
const TYPE_AAAA: u16 = 28;
const HEALTH: &str = "health.dnsfilter.milkflint.invalid";
/// What the lists of these tests block.
const ADS: &str = "||ads.example.com^\n||tracker.net^\n";
/// The loopback's index.
const LOOPBACK: u32 = 1;

/// The program: as built for the tests, or where `MILKFLINT_DNS` says.
fn program() -> PathBuf {
    std::env::var_os("MILKFLINT_DNS").map_or_else(
        || PathBuf::from(env!("CARGO_BIN_EXE_milkflint-dns")),
        PathBuf::from,
    )
}

/// A directory of the test's own, empty. Under the system's temporary
/// directory: a socket's path may not be long.
fn directory(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mfdns-{name}-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Settings with every switch on, one port and its resolver.
fn config(port: u16, upstream: u16) -> Config {
    Config {
        mode: Mode::Block,
        blocked_with: BlockedWith::NullAddress,
        ttl: 10,
        keep_browsers: Flag::On,
        private_relay_off: Flag::On,
        hourly: Flag::On,
        names: Flag::On,
        recent: Flag::On,
        protected: vec![b"lan".to_vec()],
        listeners: vec![Listener { port, upstream }],
    }
}

/// Builds an index of `list` at `index`, with the program's own `build`,
/// and returns its checksum.
fn build(index: &Path, list: &str) -> u64 {
    let text = index.with_extension("txt");
    std::fs::write(&text, list).unwrap();
    let output = Command::new(program())
        .arg("build")
        .arg(index)
        .arg(format!("block:ads={}", text.display()))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8(output.stdout).unwrap();
    let checksum = printed
        .split_whitespace()
        .find_map(|field| field.strip_prefix("checksum="))
        .unwrap();
    u64::from_str_radix(checksum, 16).unwrap()
}

/// A query for `name`, with an OPT record if `edns`.
fn query(id: u16, name: &str, kind: u16, edns: bool) -> Vec<u8> {
    let mut packet = Packet::new_query(id);
    packet.set_flags(PacketFlag::RECURSION_DESIRED);
    packet.questions.push(Question::new(
        Name::new_unchecked(name),
        QTYPE::try_from(kind).unwrap(),
        QCLASS::CLASS(CLASS::IN),
        false,
    ));
    if edns {
        *packet.opt_mut() = Some(OPT {
            opt_codes: Vec::new(),
            udp_packet_size: 1232,
            version: 0,
        });
    }
    packet.build_bytes_vec().unwrap()
}

/// An answer in words: its ID and code, "tc" if truncated, each record,
/// and whether it carries EDNS and an extended error.
fn said(bytes: &[u8]) -> String {
    let packet = Packet::parse(bytes).unwrap();
    let mut out = format!("{} {:?}", packet.id(), packet.rcode());
    if packet.has_flags(PacketFlag::TRUNCATION) {
        out.push_str(" tc");
    }
    for record in &packet.answers {
        match &record.rdata {
            RData::A(a) => write!(
                out,
                ", {} A {} {}",
                record.name,
                Ipv4Addr::from(a.address),
                record.ttl
            ),
            RData::AAAA(aaaa) => write!(
                out,
                ", {} AAAA {} {}",
                record.name,
                Ipv6Addr::from(aaaa.address),
                record.ttl
            ),
            RData::CNAME(alias) => write!(out, ", {} CNAME {}", record.name, alias.0),
            other => write!(out, ", {} {other:?}", record.name),
        }
        .unwrap();
    }
    if let Some(opt) = packet.opt() {
        out.push_str(", edns");
        for code in &opt.opt_codes {
            write!(out, " {}:{:?}", code.code, &code.data[..2]).unwrap();
        }
    }
    out
}

/// The test's resolver on loopback, UDP and TCP on one port, answering
/// as a resolver would:
///
/// - `cloaked.example` is a CNAME for `x.tracker.net`, which a list
///   blocks;
/// - `big.example` is too big for UDP: truncated there, 60 addresses
///   over TCP;
/// - `silent.example` gets no answer at all;
/// - anything else is 192.0.2.7.
///
/// It lives as long as the test program.
fn resolver() -> u16 {
    let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = udp.local_addr().unwrap().port();
    let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
    drop(std::thread::spawn(move || {
        let mut buffer = [0; 4096];
        while let Ok((len, from)) = udp.recv_from(&mut buffer) {
            if let Some(answer) = respond(&buffer[..len], false) {
                drop(udp.send_to(&answer, from));
            }
        }
    }));
    drop(std::thread::spawn(move || {
        for stream in tcp.incoming().flatten() {
            drop(std::thread::spawn(move || relay_tcp(stream)));
        }
    }));
    port
}

/// The test resolver's side of one TCP connection: a framed answer for
/// each framed query, until the front is done.
fn relay_tcp(mut stream: TcpStream) {
    let mut prefix = [0; 2];
    while stream.read_exact(&mut prefix).is_ok() {
        let mut message = vec![0; usize::from(u16::from_be_bytes(prefix))];
        if stream.read_exact(&mut message).is_err() {
            return;
        }
        if let Some(answer) = respond(&message, true) {
            let length = u16::try_from(answer.len()).unwrap().to_be_bytes();
            if stream.write_all(&[&length[..], &answer].concat()).is_err() {
                return;
            }
        }
    }
}

fn respond(query: &[u8], over_tcp: bool) -> Option<Vec<u8>> {
    let asked = Packet::parse(query).ok()?;
    let question = asked.questions.first()?.clone();
    let name = question.qname.to_string();
    if name == "silent.example" {
        return None;
    }
    let mut reply = Packet::new_reply(asked.id());
    reply.set_flags(PacketFlag::RECURSION_DESIRED | PacketFlag::RECURSION_AVAILABLE);
    *reply.opt_mut() = asked.opt().cloned();
    let address = |owner: Name<'static>, last| {
        let address = u32::from(Ipv4Addr::new(192, 0, 2, last));
        ResourceRecord::new(owner, CLASS::IN, 60, RData::A(A { address }))
    };
    let owner = Name::new_unchecked(&name).into_owned();
    match name.as_str() {
        "cloaked.example" => {
            let target = Name::new_unchecked("x.tracker.net").into_owned();
            let alias = RData::CNAME(CNAME(target.clone()));
            reply
                .answers
                .push(ResourceRecord::new(owner, CLASS::IN, 60, alias));
            reply.answers.push(address(target, 7));
        }
        "big.example" if !over_tcp => reply.set_flags(PacketFlag::TRUNCATION),
        "big.example" => {
            for last in 1..=60 {
                reply.answers.push(address(owner.clone(), last));
            }
        }
        _ => reply.answers.push(address(owner, 7)),
    }
    reply.questions.push(question);
    reply.build_bytes_vec_compressed().ok()
}

/// A running front, stopped and its files removed when dropped.
struct Front {
    child: Child,
    dir: PathBuf,
    port: u16,
}

impl Front {
    /// Starts the program in `dir`, with the settings, rules and index
    /// files already there, and waits until it answers.
    fn start(dir: PathBuf, port: u16) -> Self {
        let log = std::fs::File::create(dir.join("log")).unwrap();
        let child = Command::new(program())
            .arg("front")
            .args(["--settings", &dir.join("settings").display().to_string()])
            .args(["--policies", &dir.join("policies").display().to_string()])
            .args(["--rules", &dir.join("rules").display().to_string()])
            .args(["--index", &dir.join("index").display().to_string()])
            .args(["--control", &dir.join("control").display().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        let front = Self { child, dir, port };
        let device = front.device(Ipv4Addr::LOCALHOST.into());
        let started = Instant::now();
        device
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let health = query(1, HEALTH, TYPE_A, false);
        let mut buffer = [0; 512];
        loop {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "the front did not answer: {}",
                front.log()
            );
            assert_eq!(device.send(&health).unwrap(), health.len());
            if device.recv(&mut buffer).is_ok() {
                return front;
            }
        }
    }

    /// Writes the settings, rules and index files for a front on `port`
    /// in front of `upstream`, and starts it.
    fn with(name: &str, settings: &Config, rules: &str, list: Option<&str>) -> Self {
        let dir = directory(name);
        std::fs::write(dir.join("settings"), settings.encode()).unwrap();
        std::fs::write(dir.join("rules"), rules).unwrap();
        if let Some(list) = list {
            let _: u64 = build(&dir.join("index"), list);
        }
        Self::start(dir, settings.listeners[0].port)
    }

    /// A device's UDP socket, connected to this front on `address`.
    fn device(&self, address: IpAddr) -> UdpSocket {
        let any = match address {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        };
        let device = UdpSocket::bind((any, 0)).unwrap();
        device.connect((address, self.port)).unwrap();
        device
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        device
    }

    /// Asks over UDP from 127.0.0.1 and returns the answer in words.
    fn ask(&self, id: u16, name: &str, kind: u16, edns: bool) -> String {
        ask_on(
            &self.device(Ipv4Addr::LOCALHOST.into()),
            &query(id, name, kind, edns),
        )
    }

    /// Asks the front's control socket.
    fn control(&self, request: &Request) -> Option<Response> {
        let mut stream = UnixStream::connect(self.dir.join("control")).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(&request.encode()).ok()?;
        let mut prefix = [0; 4];
        stream.read_exact(&mut prefix).ok()?;
        let mut body = vec![0; frame_len(prefix).unwrap()];
        stream.read_exact(&mut body).unwrap();
        Some(Response::decode(&body).unwrap())
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("log")).unwrap_or_default()
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Tells it to stop, as the router's service manager does, and gives
    /// it five seconds to: how it ended, if it did.
    fn stop(&mut self) -> Option<ExitStatus> {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Some(status);
            }
            // (again, in case it came before the front listened for it)
            let _: ExitStatus = signal(self.pid(), "-TERM");
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

fn signal(pid: u32, which: &str) -> ExitStatus {
    let mut kill = Command::new("kill");
    kill.args([which, &pid.to_string()]).status().unwrap()
}

impl Drop for Front {
    fn drop(&mut self) {
        // cleanly, for what it ran to be counted
        if self.stop().is_none() {
            drop(self.child.kill());
            drop(self.child.wait());
        }
        drop(std::fs::remove_dir_all(&self.dir));
    }
}

/// Sends `packet` on `device` and returns the answer in words, or
/// "nothing" if none comes within two seconds.
fn ask_on(device: &UdpSocket, packet: &[u8]) -> String {
    assert_eq!(device.send(packet).unwrap(), packet.len());
    let mut buffer = vec![0; 65_535];
    device
        .recv(&mut buffer)
        .map_or_else(|_| "nothing".to_owned(), |len| said(&buffer[..len]))
}

/// A message with its length in front, as TCP carries it.
fn framed(message: &[u8]) -> Vec<u8> {
    let length = u16::try_from(message.len()).unwrap().to_be_bytes();
    [&length[..], message].concat()
}

/// Reads one framed message off `stream`, in words.
fn read_framed(stream: &mut TcpStream) -> String {
    let mut prefix = [0; 2];
    stream.read_exact(&mut prefix).unwrap();
    let mut message = vec![0; usize::from(u16::from_be_bytes(prefix))];
    stream.read_exact(&mut message).unwrap();
    said(&message)
}

/// The extended error a blocked answer carries: EDE 15, "Blocked".
const BLOCKED: &str = "edns 15:[0, 15]";

#[test]
fn over_udp_a_blocked_name_is_answered_here_and_the_rest_passed_on() {
    let upstream = resolver();
    let front = Front::with(
        "udp",
        &config(15_310, upstream),
        "@@||ok.tracker.net^\n||mine.example^\n",
        Some(ADS),
    );
    let cases = [
        // a list's block, with EDNS: the null address and Extended DNS Error 15
        (
            ("ads.example.com", TYPE_A, true),
            format!("1 NoError, ads.example.com A 0.0.0.0 10, {BLOCKED}"),
        ),
        (
            ("www.ads.example.com", TYPE_AAAA, true),
            format!("1 NoError, www.ads.example.com AAAA :: 10, {BLOCKED}"),
        ),
        // without EDNS, no OPT record
        (
            ("x.tracker.net", TYPE_A, false),
            "1 NoError, x.tracker.net A 0.0.0.0 10".to_owned(),
        ),
        // the user's rules: an allow over a list's block, and a block
        (
            ("ok.tracker.net", TYPE_A, true),
            "1 NoError, ok.tracker.net A 192.0.2.7 60, edns".to_owned(),
        ),
        (
            ("www.mine.example", TYPE_A, false),
            "1 NoError, www.mine.example A 0.0.0.0 10".to_owned(),
        ),
        // passed on and answered, the device's own ID back on it
        (
            ("www.example.org", TYPE_A, false),
            "1 NoError, www.example.org A 192.0.2.7 60".to_owned(),
        ),
        // its CNAME target is blocked: the answer is the blocked one
        (
            ("cloaked.example", TYPE_A, true),
            format!("1 NoError, cloaked.example A 0.0.0.0 10, {BLOCKED}"),
        ),
        // the monitor's health name, and a canary of the browsers'
        ((HEALTH, TYPE_A, false), "1 NoError".to_owned()),
        (
            ("use-application-dns.net", TYPE_A, false),
            "1 NameError".to_owned(),
        ),
    ];
    for ((name, kind, edns), expected) in cases {
        assert_eq!(front.ask(1, name, kind, edns), expected, "{name}");
    }
    // IDs are the device's own, lookups in flight or not
    for id in [0, 7, 0xFFFF] {
        assert!(
            front
                .ask(id, "www.example.org", TYPE_A, false)
                .starts_with(&format!("{id} "))
        );
        assert!(
            front
                .ask(id, "tracker.net", TYPE_A, false)
                .starts_with(&format!("{id} "))
        );
    }
}

#[test]
fn wildcard_and_typed_exceptions_on_real_dns_packets() {
    let front = Front::with(
        "typed",
        &config(15_315, resolver()),
        "",
        Some("*.wild.example\n@@||ok.wild.example^$dnstype=A\n||tracker.net^$dnstype=~CNAME\n"),
    );
    for (name, kind, answer) in [
        ("wild.example", TYPE_A, "A 192.0.2.7 60"),
        ("a.b.wild.example", TYPE_A, "A 0.0.0.0 10"),
        ("ok.wild.example", TYPE_A, "A 192.0.2.7 60"),
        ("ok.wild.example", TYPE_AAAA, "AAAA :: 10"),
        ("x.tracker.net", TYPE_A, "A 0.0.0.0 10"),
    ] {
        assert_eq!(
            front.ask(42, name, kind, false),
            format!("42 NoError, {name} {answer}")
        );
    }
    // The alias has type CNAME, even in an A response.
    assert!(
        front
            .ask(43, "cloaked.example", TYPE_A, false)
            .contains("192.0.2.7")
    );
}

#[test]
fn over_tcp_queries_and_answers_are_relayed_with_the_filter_between() {
    let upstream = resolver();
    let front = Front::with("tcp", &config(15_320, upstream), "", Some(ADS));
    let mut device = TcpStream::connect((Ipv4Addr::LOCALHOST, front.port)).unwrap();
    device
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    // two queries in one write: the blocked one answered here, the other
    // relayed, in the order the front sees them
    let both = [
        framed(&query(1, "tracker.net", TYPE_A, true)),
        framed(&query(2, "www.example.org", TYPE_A, false)),
    ]
    .concat();
    device.write_all(&both).unwrap();
    assert_eq!(
        read_framed(&mut device),
        format!("1 NoError, tracker.net A 0.0.0.0 10, {BLOCKED}")
    );
    assert_eq!(
        read_framed(&mut device),
        "2 NoError, www.example.org A 192.0.2.7 60"
    );
    // an answer too big for UDP, whole; a CNAME target blocked
    device
        .write_all(&framed(&query(3, "big.example", TYPE_A, false)))
        .unwrap();
    let big = read_framed(&mut device);
    assert!(
        big.starts_with("3 NoError, big.example A 192.0.2.1 60"),
        "{big}"
    );
    assert_eq!(big.matches(" A ").count(), 60, "{big}");
    // a query sent a byte at a time arrives whole
    for byte in framed(&query(4, "cloaked.example", TYPE_A, false)) {
        device.write_all(&[byte]).unwrap();
    }
    assert_eq!(
        read_framed(&mut device),
        "4 NoError, cloaked.example A 0.0.0.0 10"
    );
    // a device that is done sending still gets its last answer, then the end
    device
        .write_all(&framed(&query(5, "www.example.org", TYPE_A, false)))
        .unwrap();
    device.shutdown(Shutdown::Write).unwrap();
    assert_eq!(
        read_framed(&mut device),
        "5 NoError, www.example.org A 192.0.2.7 60"
    );
    let mut rest = Vec::new();
    assert_eq!(device.read_to_end(&mut rest).unwrap(), 0);

    // bytes that are not DNS end the connection
    let mut device = TcpStream::connect((Ipv4Addr::LOCALHOST, front.port)).unwrap();
    device
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    device.write_all(&[0, 3, 1, 2, 3]).unwrap();
    assert!(matches!(device.read(&mut [0; 16]), Ok(0) | Err(_)));
    // and the front goes on
    assert!(
        front
            .ask(6, "tracker.net", TYPE_A, false)
            .starts_with("6 NoError")
    );
}

#[test]
fn tcp_connections_are_capped_per_device_and_timed() {
    let upstream = resolver();
    let front = Front::with("tcp-caps", &config(15_325, upstream), "", Some(ADS));
    let connect = || {
        let device = TcpStream::connect((Ipv4Addr::LOCALHOST, front.port)).unwrap();
        device
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        device
    };
    // a device has four at once: a fifth is closed at once
    let mut four: Vec<TcpStream> = (0..4).map(|_| connect()).collect();
    let started = Instant::now();
    let mut fifth = connect();
    assert!(matches!(fifth.read(&mut [0; 16]), Ok(0) | Err(_)));
    assert!(started.elapsed() < Duration::from_secs(1));
    // and the four, saying nothing, are closed after two seconds
    for device in &mut four {
        assert!(matches!(device.read(&mut [0; 16]), Ok(0) | Err(_)));
    }
    let waited = started.elapsed();
    assert!(
        (Duration::from_millis(1900)..Duration::from_secs(4)).contains(&waited),
        "{waited:?}"
    );
    // their places are free again
    let mut device = connect();
    device
        .write_all(&framed(&query(1, "tracker.net", TYPE_A, false)))
        .unwrap();
    assert_eq!(
        read_framed(&mut device),
        "1 NoError, tracker.net A 0.0.0.0 10"
    );
}

#[test]
fn a_truncated_answer_reaches_the_device_and_tcp_has_the_rest() {
    let upstream = resolver();
    let front = Front::with("truncated", &config(15_330, upstream), "", Some(ADS));
    assert_eq!(
        front.ask(1, "big.example", TYPE_A, true),
        "1 NoError tc, edns"
    );
    let mut device = TcpStream::connect((Ipv4Addr::LOCALHOST, front.port)).unwrap();
    device
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    device
        .write_all(&framed(&query(1, "big.example", TYPE_A, true)))
        .unwrap();
    let whole = read_framed(&mut device);
    assert_eq!(whole.matches(" A ").count(), 60, "{whole}");
    assert!(!whole.contains(" tc"), "{whole}");
}

#[test]
fn answers_leave_from_the_address_and_interface_asked() {
    let upstream = resolver();
    let front = Front::with("addresses", &config(15_340, upstream), "", Some(ADS));
    let v6 = |text: &str| -> Ipv6Addr { text.parse().unwrap() };
    let cases = [
        // the device is connected to the address it asked, so an answer
        // from any other is not taken
        (
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            SocketAddr::from((Ipv4Addr::new(127, 0, 0, 2), front.port)),
        ),
        (
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            SocketAddr::from((Ipv4Addr::new(127, 0, 0, 53), front.port)),
        ),
        (
            SocketAddr::V6(SocketAddrV6::new(v6("fd53::1"), 0, 0, 0)),
            SocketAddr::V6(SocketAddrV6::new(v6("fd53::2"), front.port, 0, 0)),
        ),
        (
            SocketAddr::V6(SocketAddrV6::new(v6("::1"), 0, 0, 0)),
            SocketAddr::V6(SocketAddrV6::new(v6("fd53::1"), front.port, 0, 0)),
        ),
        (
            SocketAddr::V6(SocketAddrV6::new(v6("fe80::1"), 0, 0, LOOPBACK)),
            SocketAddr::V6(SocketAddrV6::new(v6("fe80::2"), front.port, 0, LOOPBACK)),
        ),
    ];
    for (from, to) in cases {
        let device = UdpSocket::bind(from)
            .unwrap_or_else(|error| panic!("{from}: {error}; run through rust/dns/dev/linux-run"));
        device.connect(to).unwrap();
        device
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        // answered here, and passed on and answered
        assert_eq!(
            ask_on(&device, &query(9, "tracker.net", TYPE_A, false)),
            "9 NoError, tracker.net A 0.0.0.0 10",
            "{from} to {to}"
        );
        assert_eq!(
            ask_on(&device, &query(10, "www.example.org", TYPE_A, false)),
            "10 NoError, www.example.org A 192.0.2.7 60",
            "{from} to {to}"
        );
    }
    // answered alike, but what was asked from a loopback address
    // (127.0.0.1, ::1), the router's own, is left out of the statistics:
    // only fd53::1's and fe80::1's lookups are counted
    let Some(Response::Status(status)) = front.control(&Request::Ping) else {
        panic!("{}", front.log())
    };
    assert_eq!((status.asked, status.blocked), (4, 2), "{status:?}");
    let Some(Response::Recent { rows, .. }) = front.control(&Request::Recent { skip: 0 }) else {
        panic!("{}", front.log())
    };
    assert_eq!(
        rows.iter()
            .map(|row| Ipv6Addr::from(row.device))
            .collect::<Vec<_>>(),
        [v6("fd53::1"), v6("fd53::1"), v6("fe80::1"), v6("fe80::1")]
    );
}

#[test]
fn the_control_socket_loads_reloads_pauses_and_explains() {
    let upstream = resolver();
    let dir = directory("control");
    let settings = config(15_350, upstream);
    std::fs::write(dir.join("settings"), settings.encode()).unwrap();
    let first = build(&dir.join("index"), ADS);
    let front = Front::start(dir.clone(), 15_350);

    let Some(Response::Status(status)) = front.control(&Request::Ping) else {
        panic!("{}", front.log())
    };
    assert_eq!(status.index, Some(first));
    // ads.example.com adds a marker for example.com, which blocks nothing.
    assert_eq!((status.lists, status.entries), (1, 2));
    let explained = front.control(&Request::Explain {
        name: b"x.Tracker.net".to_vec(),
        kind: TYPE_A,
        whom: Whom::Everyone,
    });
    let Some(Response::Explained(explained)) = explained else {
        panic!("{explained:?}")
    };
    assert_eq!(explained.lists, [b"ads".to_vec()]);
    assert_eq!(explained.labels, 2);

    // an index that is not the one named, is damaged, or is not there:
    // refused, and the one in use stays
    let next = dir.join("next");
    let second = build(&next, "||other.example^\n");
    assert_eq!(
        front.control(&Request::Load { checksum: second }),
        Some(Response::Refused(Refusal::WrongIndex))
    );
    let mut damaged = std::fs::read(&next).unwrap();
    damaged[70] ^= 1;
    std::fs::write(dir.join("damaged"), &damaged).unwrap();
    std::fs::rename(dir.join("damaged"), dir.join("index")).unwrap();
    assert_eq!(
        front.control(&Request::Load { checksum: second }),
        Some(Response::Refused(Refusal::NotAnIndex))
    );
    // longer than any index (a file of nothing)
    std::fs::File::create(dir.join("index"))
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    assert_eq!(
        front.control(&Request::Load { checksum: second }),
        Some(Response::Refused(Refusal::NotAnIndex))
    );
    std::fs::remove_file(dir.join("index")).unwrap();
    assert_eq!(
        front.control(&Request::Load { checksum: second }),
        Some(Response::Refused(Refusal::NoIndex))
    );
    assert!(
        front
            .ask(1, "tracker.net", TYPE_A, false)
            .contains("0.0.0.0")
    );

    // the one named: in use from the answer on
    std::fs::rename(&next, dir.join("index")).unwrap();
    let Some(Response::Status(status)) = front.control(&Request::Load { checksum: second }) else {
        panic!("{}", front.log())
    };
    assert_eq!(status.index, Some(second));
    assert!(
        front
            .ask(2, "tracker.net", TYPE_A, false)
            .contains("192.0.2.7")
    );
    assert!(
        front
            .ask(3, "www.other.example", TYPE_A, false)
            .contains("0.0.0.0")
    );
}

#[test]
fn the_control_socket_rereads_pauses_and_lets_go() {
    let upstream = resolver();
    let dir = directory("reread");
    let settings = config(15_355, upstream);
    std::fs::write(dir.join("settings"), settings.encode()).unwrap();
    let _: u64 = build(&dir.join("index"), "||other.example^\n");
    let front = Front::start(dir.clone(), 15_355);
    assert!(
        front
            .ask(1, "tracker.net", TYPE_A, false)
            .contains("192.0.2.7")
    );

    // the user's rules and the settings, read again
    std::fs::write(dir.join("rules"), "||tracker.net^\n").unwrap();
    let observe = Config {
        mode: Mode::Observe,
        ..config(15_355, upstream)
    };
    std::fs::write(dir.join("settings"), observe.encode()).unwrap();
    assert_eq!(front.control(&Request::Reload), Some(Response::Done));
    // observing: what would be blocked is passed on
    assert!(
        front
            .ask(4, "tracker.net", TYPE_A, false)
            .contains("192.0.2.7")
    );
    std::fs::write(dir.join("settings"), settings.encode()).unwrap();
    assert_eq!(front.control(&Request::Reload), Some(Response::Done));
    assert!(
        front
            .ask(5, "tracker.net", TYPE_A, false)
            .contains("0.0.0.0")
    );
    // settings that would move the ports, or that are none: refused
    std::fs::write(dir.join("settings"), config(15_356, upstream).encode()).unwrap();
    assert_eq!(
        front.control(&Request::Reload),
        Some(Response::Refused(Refusal::BadConfig))
    );
    std::fs::write(dir.join("settings"), b"not settings").unwrap();
    assert_eq!(
        front.control(&Request::Reload),
        Some(Response::Refused(Refusal::BadConfig))
    );
    assert!(
        front
            .ask(6, "tracker.net", TYPE_A, false)
            .contains("0.0.0.0")
    );

    // a pause passes everything on until it is ended
    assert_eq!(
        front.control(&Request::Pause { seconds: 600 }),
        Some(Response::Done)
    );
    assert!(
        front
            .ask(7, "www.other.example", TYPE_A, false)
            .contains("192.0.2.7")
    );
    assert_eq!(
        front.control(&Request::Pause { seconds: 0 }),
        Some(Response::Done)
    );
    assert!(
        front
            .ask(8, "www.other.example", TYPE_A, false)
            .contains("0.0.0.0")
    );

    // what is no request is not answered, and changes nothing
    let mut garbage = UnixStream::connect(dir.join("control")).unwrap();
    garbage
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    garbage
        .write_all(&[9, 0, 0, 0, 7, 7, 7, 7, 7, 7, 7, 7, 7])
        .unwrap();
    assert!(matches!(garbage.read(&mut [0; 16]), Ok(0) | Err(_)));
    // a client that says nothing is let go after a second
    let mut silent = UnixStream::connect(dir.join("control")).unwrap();
    silent
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    assert_eq!(silent.read(&mut [0; 16]).unwrap(), 0);
    let Some(Response::Status(status)) = front.control(&Request::Ping) else {
        panic!("{}", front.log())
    };
    // all six were asked from 127.0.0.1, the router itself: answered, and
    // not counted
    assert_eq!(status.asked, 0, "{status:?}");
}

/// The checksum a marker file names.
fn marker(path: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(path).ok()?;
    u64::from_str_radix(text.trim(), 16).ok()
}

#[test]
fn an_index_the_front_stopped_with_while_new_is_set_aside_for_the_one_before() {
    let upstream = resolver();
    let dir = directory("quarantine");
    std::fs::write(dir.join("settings"), config(15_365, upstream).encode()).unwrap();
    let before = build(&dir.join("index.previous"), ADS);
    let new = build(&dir.join("index"), "||other.example^\n");
    // as a front that died loading `new` leaves it
    std::fs::write(dir.join("index.loading"), format!("{new:016x}\n")).unwrap();
    let front = Front::start(dir.clone(), 15_365);

    let Some(Response::Status(status)) = front.control(&Request::Ping) else {
        panic!("{}", front.log())
    };
    assert_eq!(
        (status.index, status.quarantined),
        (Some(before), Some(new))
    );
    assert!(front.log().contains("set aside"), "{}", front.log());
    assert!(dir.join("index.quarantined").exists());
    assert!(!dir.join("index.previous").exists());
    // the one before is the index now, and is marked as new again
    assert_eq!(marker(&dir.join("index.loading")), Some(before));
    assert!(
        front
            .ask(1, "tracker.net", TYPE_A, false)
            .contains("0.0.0.0")
    );
    assert!(
        front
            .ask(2, "www.other.example", TYPE_A, false)
            .contains("192.0.2.7")
    );
    // and the one set aside is not loaded again, even put back in place
    let _: u64 = std::fs::copy(dir.join("index.quarantined"), dir.join("index.again")).unwrap();
    std::fs::rename(dir.join("index.again"), dir.join("index")).unwrap();
    assert_eq!(
        front.control(&Request::Load { checksum: new }),
        Some(Response::Refused(Refusal::Quarantined))
    );
    let Some(Response::Status(status)) = front.control(&Request::Ping) else {
        panic!("{}", front.log())
    };
    assert_eq!(status.index, Some(before));
}

#[test]
fn with_no_index_before_it_the_front_starts_with_none() {
    let upstream = resolver();
    let dir = directory("quarantine-alone");
    std::fs::write(dir.join("settings"), config(15_366, upstream).encode()).unwrap();
    let new = build(&dir.join("index"), ADS);
    std::fs::write(dir.join("index.loading"), format!("{new:016x}")).unwrap();
    let front = Front::start(dir.clone(), 15_366);
    let Some(Response::Status(status)) = front.control(&Request::Ping) else {
        panic!("{}", front.log())
    };
    assert_eq!((status.index, status.quarantined), (None, Some(new)));
    assert!(
        front
            .ask(1, "tracker.net", TYPE_A, false)
            .contains("192.0.2.7")
    );
    // the marker stays: the index under it is still the one to refuse
    assert_eq!(marker(&dir.join("index.loading")), Some(new));
}

#[test]
fn an_index_is_marked_while_new_and_the_mark_goes_with_a_clean_stop() {
    let upstream = resolver();
    let dir = directory("marker");
    std::fs::write(dir.join("settings"), config(15_367, upstream).encode()).unwrap();
    let first = build(&dir.join("index"), ADS);
    let mut front = Front::start(dir.clone(), 15_367);
    // found with no mark at a start: trusted, and not marked again
    assert!(matches!(
        front.control(&Request::Ping),
        Some(Response::Status(status)) if status.index == Some(first)
    ));
    assert!(!dir.join("index.loading").exists(), "{}", front.log());
    // a new index is marked, the old one kept as the one before
    std::fs::rename(dir.join("index"), dir.join("index.previous")).unwrap();
    let second = build(&dir.join("index"), "||other.example^\n");
    assert!(matches!(
        front.control(&Request::Load { checksum: second }),
        Some(Response::Status(status)) if status.index == Some(second)
    ));
    assert_eq!(marker(&dir.join("index.loading")), Some(second));
    // a request within its first half minute leaves the mark
    assert!(matches!(
        front.control(&Request::Ping),
        Some(Response::Status(_))
    ));
    assert_eq!(marker(&dir.join("index.loading")), Some(second));
    // stopped, not failed: no mark left to set a good index aside
    assert_eq!(front.stop().unwrap().code(), Some(0));
    assert!(!dir.join("index.loading").exists(), "{}", front.log());
}

#[test]
fn a_trusted_index_survives_a_front_that_ends_soon_after_its_start() {
    let upstream = resolver();
    let dir = directory("marker-restart");
    std::fs::write(dir.join("settings"), config(15_369, upstream).encode()).unwrap();
    let before = build(&dir.join("index.previous"), "||other.example^\n");
    let trusted = build(&dir.join("index"), ADS);
    // a stale mark, of an index no longer in place, goes at the start
    std::fs::write(dir.join("index.loading"), format!("{before:016x}\n")).unwrap();
    let mut front = Front::start(dir.clone(), 15_369);
    assert!(matches!(
        front.control(&Request::Ping),
        Some(Response::Status(status)) if status.index == Some(trusted)
    ));
    assert!(!dir.join("index.loading").exists(), "{}", front.log());
    // killed within its first seconds, for a reason not its index's
    assert!(signal(front.pid(), "-KILL").success());
    let _: ExitStatus = front.child.wait().unwrap();
    let front = Front::start(dir.clone(), 15_369);
    let Some(Response::Status(status)) = front.control(&Request::Ping) else {
        panic!("{}", front.log())
    };
    assert_eq!((status.index, status.quarantined), (Some(trusted), None));
    assert!(dir.join("index.previous").exists());
    assert!(!dir.join("index.quarantined").exists());
    assert!(
        front
            .ask(1, "tracker.net", TYPE_A, false)
            .contains("0.0.0.0")
    );
}

/// The mark goes at the first request after half a minute of service.
/// Half a minute long: check.sh's deep run takes it.
#[test]
#[ignore = "waits half a minute: check.sh's deep run takes it"]
fn the_mark_goes_once_the_index_has_served_half_a_minute() {
    let upstream = resolver();
    let dir = directory("marker-trusted");
    std::fs::write(dir.join("settings"), config(15_368, upstream).encode()).unwrap();
    let front = Front::start(dir.clone(), 15_368);
    let first = build(&dir.join("index"), ADS);
    assert!(matches!(
        front.control(&Request::Load { checksum: first }),
        Some(Response::Status(status)) if status.index == Some(first)
    ));
    assert_eq!(marker(&dir.join("index.loading")), Some(first));
    std::thread::sleep(Duration::from_secs(31));
    // nothing asked: still marked (the front keeps no timer for it)
    assert_eq!(marker(&dir.join("index.loading")), Some(first));
    assert!(matches!(
        front.control(&Request::Ping),
        Some(Response::Status(_))
    ));
    assert!(!dir.join("index.loading").exists(), "{}", front.log());
}

#[test]
fn with_no_index_and_no_resolver_it_still_answers_what_it_can() {
    // no index file, and nothing on the resolver's port
    let closed = {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket.local_addr().unwrap().port()
    };
    let front = Front::with("bare", &config(15_360, closed), "||mine.example^\n", None);
    assert!(front.log().contains("no index in use"), "{}", front.log());
    assert_eq!(
        front.ask(1, "mine.example", TYPE_A, false),
        "1 NoError, mine.example A 0.0.0.0 10"
    );
    assert_eq!(front.ask(2, "tracker.net", TYPE_A, false), "nothing");
    assert_eq!(front.ask(3, HEALTH, TYPE_A, false), "3 NoError");
    // what is no query: too short for one (dropped), another opcode (a
    // header in answer); both counted
    let device = front.device(Ipv4Addr::LOCALHOST.into());
    assert_eq!(ask_on(&device, &[1, 2, 3]), "nothing");
    let mut notify = query(4, "example.org", TYPE_A, false);
    notify[2] = 0x20;
    assert_eq!(ask_on(&device, &notify), "4 NotImplemented");
    let Some(Response::Status(status)) = front.control(&Request::Ping) else {
        panic!("{}", front.log())
    };
    assert_eq!(status.index, None);
    assert_eq!(status.dropped.unreadable, 2, "{status:?}");
}

#[test]
fn it_stops_when_told_and_will_not_start_on_settings_it_cannot_use() {
    let upstream = resolver();
    let mut front = Front::with("stop", &config(15_370, upstream), "", Some(ADS));
    let status = front.stop();
    assert_eq!(status.and_then(|s| s.code()), Some(0), "{}", front.log());
    assert!(
        front.log().ends_with("front: stopping\n"),
        "{}",
        front.log()
    );

    let dir = directory("unusable");
    let mut none = config(15_371, upstream);
    none.listeners.clear();
    std::fs::write(dir.join("settings"), none.encode()).unwrap();
    let output = Command::new(program())
        .arg("front")
        .args(["--settings", &dir.join("settings").display().to_string()])
        .args(["--policies", &dir.join("policies").display().to_string()])
        .args(["--rules", &dir.join("rules").display().to_string()])
        .args(["--index", &dir.join("index").display().to_string()])
        .args(["--control", &dir.join("control").display().to_string()])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "milkflint-dns: 0 ports: the front listens on 1 to 16\n"
    );
    drop(std::fs::remove_dir_all(dir));
}

/// The voluntary context switches of process `pid` so far.
fn switches(pid: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    status
        .lines()
        .find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

/// A floor: a front with nothing to do never wakes.
/// `IDLE_SECONDS` long, 2 by default; check.sh's deep run takes 60.
#[test]
fn an_idle_front_never_wakes() {
    let seconds: u64 = std::env::var("IDLE_SECONDS").map_or(2, |seconds| seconds.parse().unwrap());
    let upstream = resolver();
    let front = Front::with("idle", &config(15_380, upstream), "", Some(ADS));
    // a lookup answered here and one passed on and answered: nothing left
    // in flight, no deadline pending
    assert!(
        front
            .ask(1, "tracker.net", TYPE_A, false)
            .contains("0.0.0.0")
    );
    assert!(
        front
            .ask(2, "www.example.org", TYPE_A, false)
            .contains("192.0.2.7")
    );
    std::thread::sleep(Duration::from_millis(200));
    let before = switches(front.pid());
    std::thread::sleep(Duration::from_secs(seconds));
    let after = switches(front.pid());
    assert_eq!(
        after - before,
        0,
        "the front woke {} times in {seconds} idle seconds",
        after - before
    );
    // and it was idle, not gone
    assert_eq!(front.ask(3, HEALTH, TYPE_A, false), "3 NoError");
}

/// Times of `rounds` round trips of `packet` on `device`, after as many
/// again to warm up, sorted.
fn round_trips(device: &UdpSocket, packet: &mut [u8], rounds: u16) -> Vec<Duration> {
    let mut buffer = [0; 4096];
    let mut times = Vec::with_capacity(usize::from(rounds));
    for round in 0..rounds.saturating_mul(2) {
        packet[..2].copy_from_slice(&round.to_be_bytes());
        let started = Instant::now();
        assert_eq!(device.send(packet).unwrap(), packet.len());
        let len = device.recv(&mut buffer).unwrap();
        let took = started.elapsed();
        assert_eq!(buffer[..2], round.to_be_bytes(), "{}", said(&buffer[..len]));
        if round >= rounds {
            times.push(took);
        }
    }
    times.sort();
    times
}

/// The time below which `share` of `times` fall.
fn percentile(times: &[Duration], share: usize) -> Duration {
    times[(times.len() - 1) * share / 100]
}

/// A measurement: what the front costs a lookup on the router's
/// loopback.
///
/// A device's round trip to the front is the front's time with the
/// device's own send, receive and wake-up on top, so it is more than the
/// time inside the router (kernel receipt to send), never less:
/// a round trip within the budget is a front within it. What the front
/// adds to a lookup it passes on is the round trip through it to the
/// test's resolver, less the round trip to that resolver directly.
#[test]
#[ignore = "a measurement for the router: rust/dns/dev/router-loopback runs it there"]
fn loopback_latency() {
    const ROUNDS: u16 = 20_000;
    let upstream = resolver();
    let front = Front::with("latency", &config(15_390, upstream), "", Some(ADS));
    let device = front.device(Ipv4Addr::LOCALHOST.into());
    let blocked = round_trips(
        &device,
        &mut query(0, "ads.example.com", TYPE_A, true),
        ROUNDS,
    );
    let passed_on = round_trips(
        &device,
        &mut query(0, "www.example.org", TYPE_A, true),
        ROUNDS,
    );
    let direct = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    direct.connect((Ipv4Addr::LOCALHOST, upstream)).unwrap();
    direct
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let resolver = round_trips(
        &direct,
        &mut query(0, "www.example.org", TYPE_A, true),
        ROUNDS,
    );

    let added = percentile(&passed_on, 50).saturating_sub(percentile(&resolver, 50));
    let mut report = String::new();
    for (what, times) in [
        ("blocked, answered by the front", &blocked),
        ("passed on, through the front", &passed_on),
        ("the resolver directly", &resolver),
    ] {
        writeln!(
            report,
            "{what}: median {:?}, 90% {:?}, 99% {:?}, max {:?}",
            percentile(times, 50),
            percentile(times, 90),
            percentile(times, 99),
            times[times.len() - 1]
        )
        .unwrap();
    }
    writeln!(
        report,
        "the front adds to a lookup passed on: median {added:?}"
    )
    .unwrap();
    std::io::stdout()
        .lock()
        .write_all(report.as_bytes())
        .unwrap();

    // the budgets
    assert!(
        percentile(&blocked, 50) <= Duration::from_micros(50),
        "{report}"
    );
    assert!(
        percentile(&blocked, 99) <= Duration::from_micros(150),
        "{report}"
    );
    assert!(added <= Duration::from_micros(80), "{report}");
}

#[test]
fn profiles_are_read_at_a_start_and_again_when_asked() {
    let upstream = resolver();
    let dir = directory("profiles");
    std::fs::write(dir.join("settings"), config(15_395, upstream).encode()).unwrap();
    let _: u64 = build(&dir.join("index"), ADS);
    // 127.0.0.1 without the list, with safe results
    let profile = |tag, skip, safe_search| Profile {
        tag,
        own_filtering: Flag::On,
        skip,
        blocking: Flag::On,
        safe_search,
        youtube: Restrict::Off,
        apps: 0,
        allowed: 0,
        soon: 0,
        soon_at: 0,
    };
    let loopback = Ipv4Addr::LOCALHOST.to_ipv6_mapped().octets();
    let mut policies = Policies {
        lists: vec![b"ads".to_vec()],
        profiles: vec![profile(0, 0, Flag::Off), profile(5, 1, Flag::On)],
        clients: vec![Client {
            address: loopback,
            profile: 1,
        }],
        subnets: Vec::new(),
        apps: Vec::new(),
    };
    std::fs::write(dir.join("policies"), policies.encode()).unwrap();
    let front = Front::start(dir.clone(), 15_395);

    assert!(
        front
            .ask(1, "ads.example.com", TYPE_A, false)
            .contains("192.0.2.7")
    );
    let safe = "2 NoError, www.google.com CNAME forcesafesearch.google.com, \
                forcesafesearch.google.com A 192.0.2.7 10";
    assert_eq!(front.ask(2, "www.google.com", TYPE_A, false), safe);
    // and over TCP
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, 15_395)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .write_all(&framed(&query(2, "www.google.com", TYPE_A, false)))
        .unwrap();
    assert_eq!(read_framed(&mut stream), safe);

    // the binding taken away: read when asked, not before
    policies.clients.clear();
    std::fs::write(dir.join("policies"), policies.encode()).unwrap();
    assert_eq!(front.ask(2, "www.google.com", TYPE_A, false), safe);
    assert_eq!(
        front.control(&Request::ReloadPolicies),
        Some(Response::Done)
    );
    assert!(
        front
            .ask(3, "ads.example.com", TYPE_A, false)
            .contains("0.0.0.0")
    );
    assert_eq!(
        front.ask(4, "www.google.com", TYPE_A, false),
        "4 NoError, www.google.com A 192.0.2.7 60"
    );
    // a file that is not one: refused, and the ones in use stay
    std::fs::write(dir.join("policies"), b"not policies").unwrap();
    assert_eq!(
        front.control(&Request::ReloadPolicies),
        Some(Response::Refused(Refusal::BadPolicies))
    );
    assert!(
        front
            .ask(5, "ads.example.com", TYPE_A, false)
            .contains("0.0.0.0")
    );
}

#[test]
fn a_damaged_policy_file_does_not_stop_the_front() {
    let upstream = resolver();
    let dir = directory("damaged-policies");
    std::fs::write(dir.join("settings"), config(15_396, upstream).encode()).unwrap();
    let _: u64 = build(&dir.join("index"), ADS);
    std::fs::write(dir.join("policies"), b"not policies").unwrap();
    let front = Front::start(dir.clone(), 15_396);
    // everyone is filtered alike
    let blocked = |id| {
        front
            .ask(id, "ads.example.com", TYPE_A, false)
            .contains("0.0.0.0")
    };
    assert!(blocked(1));
    // until the router's side has written it again
    std::fs::write(dir.join("policies"), Policies::default().encode()).unwrap();
    assert_eq!(
        front.control(&Request::ReloadPolicies),
        Some(Response::Done)
    );
    assert!(blocked(2));
}

/// With no marker to be had, the front serves all the same and says so.
#[test]
fn a_marker_that_cannot_be_written_stops_nothing() {
    let upstream = resolver();
    let dir = directory("no-marker");
    std::fs::write(dir.join("settings"), config(15_384, upstream).encode()).unwrap();
    // a folder in its place
    std::fs::create_dir_all(dir.join("index.loading").join("in-the-way")).unwrap();
    let mut front = Front::start(dir.clone(), 15_384);
    let checksum = build(&dir.join("index"), ADS);
    assert!(matches!(
        front.control(&Request::Load { checksum }),
        Some(Response::Status(status)) if status.index == Some(checksum)
    ));
    assert_eq!(front.stop().unwrap().code(), Some(0));
    let log = front.log();
    for said in [
        "the index's marker could not be written: ",
        "the index's marker could not be removed: ",
    ] {
        assert!(log.contains(said), "{log}");
    }
}

/// More clients of the control socket than it has places for: those past
/// them are let go at once, and the front goes on.
#[test]
fn control_connections_are_capped() {
    let upstream = resolver();
    let front = Front::with("askers", &config(15_385, upstream), "", None);
    let connect = || {
        let stream = UnixStream::connect(front.dir.join("control")).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        stream
    };
    let held: Vec<UnixStream> = (0..4).map(|_| connect()).collect();
    assert_eq!(connect().read(&mut [0; 1]).unwrap(), 0);
    drop(held);
    // their places are free once the front has seen them go
    let started = Instant::now();
    while front.control(&Request::Ping).is_none() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{}",
            front.log()
        );
    }
}
