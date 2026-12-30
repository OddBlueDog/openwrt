//! Messages built by hand, and what reading and writing them keeps.

use super::*;

/// A name in wire form, uncompressed.
pub(crate) fn wire(name: &str) -> Vec<u8> {
    Name::from_text(name.as_bytes()).unwrap().as_wire().to_vec()
}

fn record(name: &str, kind: u16, data: &[u8]) -> Vec<u8> {
    let length = u16::try_from(data.len()).unwrap().to_be_bytes();
    [
        &wire(name),
        kind.to_be_bytes().as_slice(),
        &[0x80, 1, 0, 0, 0, 120],
        &length,
        data,
    ]
    .concat()
}

pub(crate) fn a(name: &str, address: [u8; 4]) -> Vec<u8> {
    record(name, kind::A, &address)
}

pub(crate) fn aaaa(name: &str, address: &str) -> Vec<u8> {
    let address: std::net::Ipv6Addr = address.parse().unwrap();
    record(name, kind::AAAA, &address.octets())
}

pub(crate) fn ptr(name: &str, to: &str) -> Vec<u8> {
    record(name, kind::PTR, &wire(to))
}

pub(crate) fn srv(name: &str, target: &str) -> Vec<u8> {
    let data = [[0, 0, 0, 0, 0x1f, 0x90].as_slice(), &wire(target)].concat();
    record(name, kind::SRV, &data)
}

pub(crate) fn txt(name: &str, text: &str) -> Vec<u8> {
    let data = [
        [u8::try_from(text.len()).unwrap()].as_slice(),
        text.as_bytes(),
    ]
    .concat();
    record(name, kind::TXT, &data)
}

pub(crate) fn other(name: &str, kind: u16, data: &[u8]) -> Vec<u8> {
    record(name, kind, data)
}

fn header(flags: u16, counts: [usize; 4]) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend(flags.to_be_bytes());
    for n in counts {
        out.extend(u16::try_from(n).unwrap().to_be_bytes());
    }
    out
}

/// A response with these answers and additionals.
pub(crate) fn response(answers: &[Vec<u8>], additionals: &[Vec<u8>]) -> Vec<u8> {
    let mut out = header(0x8400, [0, answers.len(), 0, additionals.len()]);
    for r in answers.iter().chain(additionals) {
        out.extend(r);
    }
    out
}

/// A query for each name and type, with a unicast answer asked for, and the
/// answers it knows already.
pub(crate) fn query(questions: &[(&str, u16)], known: &[Vec<u8>]) -> Vec<u8> {
    let mut out = header(0, [questions.len(), known.len(), 0, 0]);
    for (name, kind) in questions {
        out.extend(wire(name));
        out.extend(kind.to_be_bytes());
        out.extend([0x80, 1]);
    }
    for r in known {
        out.extend(r);
    }
    out
}

/// A message as text, a line per question and record.
pub(crate) fn lines(packet: &[u8]) -> Vec<String> {
    let p = parse(packet).unwrap();
    let mut out: Vec<String> = p
        .questions
        .iter()
        .map(|q| format!("? {} {} {:x}", q.name, q.kind, q.class))
        .collect();
    out.extend(p.records.iter().map(|r| {
        let data = r
            .data
            .name
            .as_ref()
            .map_or_else(|| format!("{:?}", r.data.head), ToString::to_string);
        format!("{:?} {} {} {data}", r.section, r.name, r.kind)
    }));
    out
}

#[test]
fn written_again_it_reads_the_same_and_is_smaller() {
    let packet = response(
        &[
            ptr("_ipp._tcp.local", "Printer._ipp._tcp.local"),
            srv("Printer._ipp._tcp.local", "printer.local"),
            txt("Printer._ipp._tcp.local", "rp=print"),
            other("local", 15, &[vec![0, 10], wire("printer.local")].concat()),
            other(
                "printer.local",
                47,
                &[wire("printer.local"), vec![0, 1, 0x40]].concat(),
            ),
        ],
        &[a("printer.local", [192, 168, 20, 5])],
    );
    let written = write(&parse(&packet).unwrap()).unwrap();
    assert_eq!(lines(&written), lines(&packet));
    assert!(written.len() < packet.len());
    // and once more: the pointers written are ones it reads
    assert_eq!(write(&parse(&written).unwrap()).unwrap(), written);
}

#[test]
fn compressed_names_in_data_are_read_out() {
    // a PTR whose owner and target both point back into the question
    let packet = [
        header(0x8400, [1, 1, 0, 0]).as_slice(),
        &wire("_ipp._tcp.local"),
        &[0, 12, 0, 1],
        &[0xc0, 12, 0, 12, 0, 1, 0, 0, 0, 120, 0, 4, 1, b'p', 0xc0, 12],
    ]
    .concat();
    assert_eq!(
        lines(&packet),
        [
            "? _ipp._tcp.local. 12 1",
            "Answer _ipp._tcp.local. 12 p._ipp._tcp.local."
        ]
    );
}

#[test]
fn what_is_cut_short_or_wrong_is_dropped_whole() {
    let good = response(&[srv("a._ipp._tcp.local", "a.local")], &[]);
    assert!(parse(&good).is_some());
    for cut in 0..good.len() {
        assert!(parse(&good[..cut]).is_none(), "{cut}");
    }
    // an opcode, a response code
    for flags in [0x2800_u16, 0x8403] {
        let mut bad = good.clone();
        bad[2..4].copy_from_slice(&flags.to_be_bytes());
        assert!(parse(&bad).is_none(), "{flags:x}");
    }
    // a name in the data that stops short of its end, or runs past it
    let short = [wire("a.local"), vec![0]].concat();
    assert!(parse(&response(&[other("x.local", kind::PTR, &short)], &[])).is_none());
    assert!(parse(&response(&[other("x.local", kind::PTR, b"\x05ab")], &[])).is_none());
    assert!(parse(&response(&[other("x.local", kind::SRV, &[0, 0])], &[])).is_none());
}

#[test]
fn compression_loops_are_refused() {
    // a name that points at itself, one that points forward, and two that
    // point at each other
    for name in [&[0xc0, 12][..], &[0xc0, 14], &[1, b'a', 0xc0, 12]] {
        let packet = [header(0, [1, 0, 0, 0]).as_slice(), name, &[0, 12, 0, 1]].concat();
        assert!(parse(&packet).is_none(), "{name:?}");
    }
    let in_data = response(&[other("x.local", kind::PTR, &[0xc0, 0xff])], &[]);
    assert!(parse(&in_data).is_none());
}

#[test]
fn records_it_wont_rewrite_are_left_out() {
    let packet = response(
        &[
            other("x.local", 6, &[0; 22]),
            other("x.local", kind::A, &[1, 2, 3]),
            other("x.local", kind::AAAA, &[1; 4]),
            a("x.local", [10, 0, 0, 1]),
        ],
        &[],
    );
    assert_eq!(lines(&packet), ["Answer x.local. 1 [10, 0, 0, 1]"]);
}

#[test]
fn too_much_in_one_message() {
    let names = vec![("a.local", 1); MAX_ENTRIES + 1];
    assert!(parse(&query(&names[..MAX_ENTRIES], &[])).is_some());
    assert!(parse(&query(&names, &[])).is_none());
    assert!(parse(&[0; MAX_PAYLOAD + 1]).is_none());
}

#[test]
fn one_that_would_swell_past_a_message_is_not_written() {
    let asked = query(&[("a.local", 1)], &[]);
    let p = parse(&asked).unwrap();
    let mut swollen = p.clone();
    let record = Record {
        section: Section::Answer,
        name: p.questions[0].name.clone(),
        kind: kind::TXT,
        class: 1,
        ttl: 1,
        data: Data {
            head: &[0; 200],
            name: None,
            tail: &[],
        },
    };
    swollen.records = vec![record.clone(); 60];
    assert!(write(&swollen).is_none());
    // nor one whose name comes later than a pointer to it could say
    swollen.records = vec![Record {
        data: Data {
            head: &[0; 0x4000],
            name: Some(Name::from_text(b"b.local").unwrap()),
            tail: &[],
        },
        ..record
    }];
    assert!(write(&swollen).is_none());
}
