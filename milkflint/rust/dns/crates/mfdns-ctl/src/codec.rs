//! The bytes of a message: little-endian numbers, and byte strings and
//! lists behind a 16-bit count.

use alloc::vec::Vec;

use crate::CtlError;

/// Appends fields to a message.
#[derive(Default)]
pub(crate) struct Out(pub(crate) Vec<u8>);

impl Out {
    pub(crate) fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    pub(crate) fn u16(&mut self, value: u16) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    /// A count of things that follow: what does not fit 16 bits is cut to
    /// what does, by the caller, before it gets here.
    pub(crate) fn count(&mut self, count: usize) {
        self.u16(u16::try_from(count).unwrap_or(u16::MAX));
    }

    /// An index's checksum, or none: a flag, then the checksum (0 for
    /// none, so each has one encoding).
    pub(crate) fn checksum(&mut self, checksum: Option<u64>) {
        self.u8(u8::from(checksum.is_some()));
        self.u64(checksum.unwrap_or(0));
    }

    /// A byte string: at most 65,535 octets of it.
    pub(crate) fn bytes(&mut self, bytes: &[u8]) {
        let kept = bytes.get(..usize::from(u16::MAX)).unwrap_or(bytes);
        self.count(kept.len());
        self.0.extend_from_slice(kept);
    }
}

/// Takes fields off the front of a message; anything that is not there is
/// an error, never a guess.
pub(crate) struct In<'a>(pub(crate) &'a [u8]);

impl<'a> In<'a> {
    /// The next `N` octets, as they are.
    pub(crate) fn take<const N: usize>(&mut self) -> Result<[u8; N], CtlError> {
        let (chunk, rest) = self.0.split_first_chunk::<N>().ok_or(CtlError::Truncated)?;
        self.0 = rest;
        Ok(*chunk)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, CtlError> {
        self.take::<1>().map(|[octet]| octet)
    }

    pub(crate) fn u16(&mut self) -> Result<u16, CtlError> {
        self.take().map(u16::from_le_bytes)
    }

    pub(crate) fn u32(&mut self) -> Result<u32, CtlError> {
        self.take().map(u32::from_le_bytes)
    }

    pub(crate) fn u64(&mut self) -> Result<u64, CtlError> {
        self.take().map(u64::from_le_bytes)
    }

    pub(crate) fn count(&mut self) -> Result<usize, CtlError> {
        self.u16().map(usize::from)
    }

    /// What [`Out::checksum`] wrote: no checksum with a flag of 0 and
    /// nothing but zeros after it.
    pub(crate) fn checksum(&mut self) -> Result<Option<u64>, CtlError> {
        let flag = self.u8()?;
        let checksum = self.u64()?;
        match (flag, checksum) {
            (0, 0) => Ok(None),
            (1, checksum) => Ok(Some(checksum)),
            _ => Err(CtlError::Value),
        }
    }

    pub(crate) fn bytes(&mut self) -> Result<&'a [u8], CtlError> {
        let len = self.count()?;
        let (bytes, rest) = self.0.split_at_checked(len).ok_or(CtlError::Truncated)?;
        self.0 = rest;
        Ok(bytes)
    }

    /// A list: a count, then that many of what `one` reads.
    pub(crate) fn list<T>(
        &mut self,
        mut one: impl FnMut(&mut Self) -> Result<T, CtlError>,
    ) -> Result<Vec<T>, CtlError> {
        let count = self.count()?;
        // every item is at least an octet: a count the bytes cannot back
        // is refused before anything is allocated for it
        if count > self.0.len() {
            return Err(CtlError::Truncated);
        }
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            items.push(one(self)?);
        }
        Ok(items)
    }

    /// The message ends here, or it is not the message it claims to be.
    pub(crate) const fn end(&self) -> Result<(), CtlError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(CtlError::Trailing)
        }
    }
}
