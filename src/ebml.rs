//! EBML (RFC 8794): the numbers, elements and values that Matroska is made of.

use crate::error::{Error, Result};

/// Reads bytes from the front of a slice.
#[derive(Clone, Copy)]
pub struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or(Error::UnexpectedEnd)?;
        self.0 = rest;
        Ok(taken)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    /// Takes a number of variable size. Returns it with its length marker, and
    /// its length in bytes.
    fn variable_size(&mut self) -> Result<(u64, u32)> {
        let first = self.u8()?;
        let length = first.leading_zeros() + 1;
        if length > 8 {
            return Err(Error::Invalid("number of variable size"));
        }
        let rest = self.take(length as usize - 1)?;
        let value = rest
            .iter()
            .fold(first.into(), |n, &byte| n << 8 | u64::from(byte));
        Ok((value, length))
    }

    /// Takes a number of variable size. Returns `None` if all its bits are
    /// set, which stands for an unknown size.
    pub fn number(&mut self) -> Result<Option<u64>> {
        let (value, length) = self.variable_size()?;
        let mask = (1 << (7 * length)) - 1;
        Ok(Some(value & mask).filter(|&value| value != mask))
    }

    /// Takes a signed number of variable size, as used in EBML lacing.
    pub fn signed_number(&mut self) -> Result<i64> {
        let (value, length) = self.variable_size()?;
        let bits = 7 * length;
        let value = value & ((1 << bits) - 1);
        Ok(value as i64 - ((1 << (bits - 1)) - 1))
    }

    /// Takes the ID and the size of an element. The size is `None` if it is
    /// unknown.
    pub fn element_header(&mut self) -> Result<(u32, Option<u64>)> {
        let (id, length) = self.variable_size()?;
        if length > 4 {
            return Err(Error::Invalid("element ID"));
        }
        Ok((id as u32, self.number()?))
    }
}

/// The contents of an element that is in memory, made of other elements.
///
/// Values that are missing, empty or of an impossible size are `None`, for
/// which the default applies.
#[derive(Clone, Copy)]
pub struct Master<'a>(pub &'a [u8]);

impl<'a> Master<'a> {
    /// Iterates over the elements. Stops at the first with an impossible size.
    pub fn elements(self) -> impl Iterator<Item = (u32, &'a [u8])> {
        let mut rest = Bytes(self.0);
        std::iter::from_fn(move || {
            let (id, size) = rest.element_header().ok()?;
            let size = usize::try_from(size?).ok()?;
            Some((id, rest.take(size).ok()?))
        })
    }

    pub fn all(self, wanted: u32) -> impl Iterator<Item = &'a [u8]> {
        let ours = self.elements().filter(move |(id, _)| *id == wanted);
        ours.map(|(_, contents)| contents)
    }

    pub fn masters(self, wanted: u32) -> impl Iterator<Item = Master<'a>> {
        self.all(wanted).map(Master)
    }

    pub fn binary(self, wanted: u32) -> Option<&'a [u8]> {
        self.all(wanted).next()
    }

    pub fn master(self, wanted: u32) -> Option<Master<'a>> {
        self.binary(wanted).map(Master)
    }

    pub fn unsigned(self, wanted: u32) -> Option<u64> {
        unsigned(self.binary(wanted)?)
    }

    pub fn flag(self, wanted: u32, default: bool) -> bool {
        self.unsigned(wanted).map_or(default, |value| value != 0)
    }

    pub fn signed(self, wanted: u32) -> Option<i64> {
        signed(self.binary(wanted)?)
    }

    pub fn float(self, wanted: u32) -> Option<f64> {
        let data = self.binary(wanted)?;
        let value = match data.len() {
            4 => f32::from_be_bytes(data.try_into().ok()?).into(),
            8 => f64::from_be_bytes(data.try_into().ok()?),
            _ => return None,
        };
        Some(value).filter(|value| value.is_finite())
    }

    pub fn string(self, wanted: u32) -> Option<String> {
        self.binary(wanted).map(string)
    }
}

pub fn unsigned(data: &[u8]) -> Option<u64> {
    if data.is_empty() || data.len() > 8 {
        return None;
    }
    Some(data.iter().fold(0, |n, &byte| n << 8 | u64::from(byte)))
}

pub fn signed(data: &[u8]) -> Option<i64> {
    let value = unsigned(data)?;
    let unused = 64 - 8 * data.len();
    Some((value << unused) as i64 >> unused)
}

/// Strings can end in zeros. Bytes that are not UTF-8 are replaced.
pub fn string(data: &[u8]) -> String {
    let end = data.iter().position(|&byte| byte == 0);
    String::from_utf8_lossy(&data[..end.unwrap_or(data.len())]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        let parse = |data: &[u8]| Bytes(data).number();
        assert_eq!(parse(&[0x81]).unwrap(), Some(1));
        assert_eq!(parse(&[0x40, 0x02]).unwrap(), Some(2));
        assert_eq!(parse(&[0xff]).unwrap(), None);
        assert_eq!(parse(&[1, 0, 0, 0, 0, 0, 0, 9]).unwrap(), Some(9));
        let unknown = [1, 255, 255, 255, 255, 255, 255, 255];
        assert_eq!(parse(&unknown).unwrap(), None);
        assert!(parse(&[0, 1]).is_err());
        assert!(parse(&[0x40]).is_err());
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn signed_numbers() {
        let parse = |data: &[u8]| Bytes(data).signed_number().unwrap();
        assert_eq!(parse(&[0x80]), -63);
        assert_eq!(parse(&[0xbf]), 0);
        assert_eq!(parse(&[0xff]), 64);
        assert_eq!(parse(&[0x5f, 0xff]), 0);
        assert_eq!(parse(&[0x5f, 0x37]), -200);
    }

    #[test]
    fn values() {
        assert_eq!(unsigned(&[1, 0]), Some(256));
        assert_eq!(unsigned(&[255; 8]), Some(u64::MAX));
        assert_eq!(unsigned(&[]), None);
        assert_eq!(unsigned(&[0; 9]), None);
        assert_eq!(signed(&[0xff]), Some(-1));
        assert_eq!(signed(&[0x7f, 0xff]), Some(32767));
        assert_eq!(signed(&[0x80, 0, 0, 0, 0, 0, 0, 0]), Some(i64::MIN));
        assert_eq!(string(b"Moonforge\0\0"), "Moonforge");
    }

    #[test]
    fn elements_stop_at_an_impossible_size() {
        let data = [0xd7, 0x81, 5, 0x83, 0x81, 1, 0x86, 0x89, b'V'];
        let master = Master(&data);
        assert_eq!(master.elements().count(), 2);
        assert_eq!(master.unsigned(0x83), Some(1));
        assert_eq!(master.string(0x86), None);
    }
}
