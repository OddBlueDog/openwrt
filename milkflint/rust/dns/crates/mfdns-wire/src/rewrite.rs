//! Asking the resolver for one name in place of another, and giving its
//! answer back as the answer to the first.

use crate::query::Edns;
use crate::reader::flag;
use crate::reply::{Asked, BufferTooSmall, QUESTION_NAME, Ttl, Writer};
use crate::{Class, Rcode, RecordType, Response};

/// The octets of an OPT record with no options.
const OPT_LEN: usize = 11;

/// Writes the query `asked` for the name `target` (as it goes on the wire)
/// in place of its own, and returns its length: the same ID, type, class
/// and RD and CD bits.
///
/// It always has an OPT record, so that the whole answer comes back however
/// little the asker takes.
///
/// # Errors
///
/// [`BufferTooSmall`] if `buffer` is shorter than the query, or `asked`
/// holds no question.
pub fn write_renamed_query(
    asked: &Asked<'_>,
    target: &[u8],
    buffer: &mut [u8],
) -> Result<usize, BufferTooSmall> {
    let (_, kind_and_class) = asked
        .question
        .split_last_chunk::<4>()
        .ok_or(BufferTooSmall)?;
    let mut out = Writer { buffer, used: 0 };
    for word in [asked.id, asked.echo.flags, 1, 0, 0, 1] {
        out.u16(word)?;
    }
    out.put(target)?;
    out.put(kind_and_class)?;
    out.opt(asked.echo.edns.unwrap_or(Edns { dnssec_ok: false }))?;
    out.u16(0)?;
    Ok(out.used)
}

/// Writes the answer to the query `asked` from `response`, the answer for
/// the name `target` asked in its place, and returns its length.
///
/// The asker's question is followed by a CNAME from its name to `target`,
/// then by the addresses of the type it asked for, each owned by `target`,
/// as many as fit. No record is cached longer than `ttl`. The response code
/// and the truncated bit are the resolver's; with a code other than
/// NOERROR or NXDOMAIN there are no records.
///
/// # Errors
///
/// [`BufferTooSmall`] if `buffer` does not hold the question and the CNAME,
/// or `asked` holds no question.
pub fn write_restored_answer(
    asked: &Asked<'_>,
    target: &[u8],
    response: &Response<'_>,
    ttl: Ttl,
    buffer: &mut [u8],
) -> Result<usize, BufferTooSmall> {
    let (_, kind_and_class) = asked
        .question
        .split_last_chunk::<4>()
        .ok_or(BufferTooSmall)?;
    let [kind_high, kind_low, ..] = *kind_and_class;
    let kind = RecordType(u16::from_be_bytes([kind_high, kind_low]));
    let rcode = response.rcode();
    let named = rcode == Rcode::NOERROR || rcode == Rcode::NXDOMAIN;
    let flags = flag::RESPONSE
        | flag::RECURSION_AVAILABLE
        | asked.echo.flags
        | u16::from(rcode.0) & flag::RCODE
        | if response.truncated() {
            flag::TRUNCATED
        } else {
            0
        };
    let additionals = u16::from(asked.echo.edns.is_some());
    let mut out = Writer { buffer, used: 0 };
    for word in [asked.id, flags, 1, 0, 0, additionals] {
        out.u16(word)?;
    }
    out.put(asked.question)?;
    // room kept for the OPT record, which goes after the addresses
    let reserved = if asked.echo.edns.is_some() {
        OPT_LEN
    } else {
        0
    };
    let mut answers = 0_u16;
    if named {
        let at = record(
            &mut out,
            QUESTION_NAME,
            RecordType::CNAME,
            ttl.as_secs(),
            target,
        )?;
        answers = 1;
        // a compression pointer to the CNAME's data: the target's name
        let owner = u16::try_from(at)
            .ok()
            .filter(|at| *at < 0x4000)
            .map(|at| (0xC000 | at).to_be_bytes())
            .ok_or(BufferTooSmall)?;
        for found in response.answers() {
            let length = found.data_end.saturating_sub(found.data);
            let address = found.class == Class::IN
                && found.kind == kind
                && matches!((kind, length), (RecordType::A, 4) | (RecordType::AAAA, 16));
            let Some(data) = response
                .packet()
                .get(found.data..found.data_end)
                .filter(|_| address)
            else {
                continue;
            };
            // the pointer, type, class, TTL and length, then the data
            let size = data.len().saturating_add(12);
            if out.used.saturating_add(size).saturating_add(reserved) > out.buffer.len() {
                break;
            }
            let ttl = found.ttl.min(ttl.as_secs());
            let _data: usize = record(&mut out, owner, kind, ttl, data)?;
            answers = answers.saturating_add(1);
        }
    }
    if let Some(edns) = asked.echo.edns {
        out.opt(edns)?;
        out.u16(0)?;
    }
    out.buffer
        .get_mut(6..8)
        .ok_or(BufferTooSmall)?
        .copy_from_slice(&answers.to_be_bytes());
    Ok(out.used)
}

/// Writes one record of the Internet class and returns where its data
/// starts.
fn record(
    out: &mut Writer<'_>,
    owner: [u8; 2],
    kind: RecordType,
    ttl: u32,
    data: &[u8],
) -> Result<usize, BufferTooSmall> {
    out.put(&owner)?;
    out.u16(kind.0)?;
    out.u16(Class::IN.0)?;
    out.put(&ttl.to_be_bytes())?;
    out.u16(u16::try_from(data.len()).map_err(|_| BufferTooSmall)?)?;
    let at = out.used;
    out.put(data)?;
    Ok(at)
}
