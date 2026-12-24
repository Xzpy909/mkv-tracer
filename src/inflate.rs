//! Zlib (RFC 1950) and DEFLATE (RFC 1951) decompression.

use crate::error::{Error, Result};

const INVALID: Error = Error::Invalid("zlib data");

/// The longest code, in bits.
const MAX_BITS: usize = 15;

/// Lengths of matches: the smallest for each symbol from 257 on, and the number
/// of extra bits.
const LENGTHS: [(u16, u8); 29] = [
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 0),
    (11, 1),
    (13, 1),
    (15, 1),
    (17, 1),
    (19, 2),
    (23, 2),
    (27, 2),
    (31, 2),
    (35, 3),
    (43, 3),
    (51, 3),
    (59, 3),
    (67, 4),
    (83, 4),
    (99, 4),
    (115, 4),
    (131, 5),
    (163, 5),
    (195, 5),
    (227, 5),
    (258, 0),
];

/// The order in which the lengths of the code length codes are stored.
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Decompresses zlib data, up to a limit for the size of the result.
pub fn zlib(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    const DEFLATE: u8 = 8;
    let &[method, flags, ref rest @ ..] = data else {
        return Err(INVALID);
    };
    let has_dictionary = flags & 0x20 != 0;
    let check = u16::from_be_bytes([method, flags]) % 31;
    if method & 15 != DEFLATE || check != 0 || has_dictionary {
        return Err(INVALID);
    }
    let mut bits = Bits {
        data: rest,
        buffer: 0,
        count: 0,
    };
    let out = inflate(&mut bits, limit)?;
    // The checksum starts at the next whole byte.
    bits.take(bits.count % 8)?;
    let mut checksum = 0;
    for _ in 0..4 {
        checksum = checksum << 8 | bits.take(8)?;
    }
    if checksum != adler32(&out) {
        return Err(Error::Invalid("checksum of zlib data"));
    }
    Ok(out)
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    // As many bytes as fit without overflow.
    for part in data.chunks(5552) {
        for &byte in part {
            a += u32::from(byte);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    b << 16 | a
}

/// Reads bits, the lowest of each byte first.
struct Bits<'a> {
    data: &'a [u8],
    buffer: u32,
    count: u32,
}

impl Bits<'_> {
    /// Takes up to 16 bits.
    fn take(&mut self, count: u32) -> Result<u32> {
        while self.count < count {
            let (&byte, rest) = self.data.split_first().ok_or(INVALID)?;
            self.data = rest;
            self.buffer |= u32::from(byte) << self.count;
            self.count += 8;
        }
        let value = self.buffer & ((1 << count) - 1);
        self.buffer >>= count;
        self.count -= count;
        Ok(value)
    }
}

/// A Huffman code: how many codes there are of each length, and the symbols in
/// the order of their codes.
struct Code {
    counts: [u16; MAX_BITS + 1],
    symbols: Vec<u16>,
}

impl Code {
    fn new(lengths: &[u8]) -> Result<Code> {
        let mut counts = [0; MAX_BITS + 1];
        for &length in lengths {
            counts[usize::from(length)] += 1;
        }
        counts[0] = 0;
        let mut left = 1;
        let mut starts = [0; MAX_BITS + 2];
        for length in 1..=MAX_BITS {
            left = 2 * left - i32::from(counts[length]);
            if left < 0 {
                return Err(INVALID);
            }
            starts[length + 1] = starts[length] + usize::from(counts[length]);
        }
        let mut symbols = vec![0; starts[MAX_BITS + 1]];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                let place = &mut starts[usize::from(length)];
                symbols[*place] = symbol as u16;
                *place += 1;
            }
        }
        Ok(Code { counts, symbols })
    }

    fn decode(&self, bits: &mut Bits) -> Result<usize> {
        let mut code = 0;
        let mut first = 0;
        let mut index = 0;
        for &count in &self.counts[1..] {
            let count = usize::from(count);
            code |= bits.take(1)? as usize;
            if code < first + count {
                return Ok(self.symbols[index + code - first].into());
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(INVALID)
    }
}

fn inflate(bits: &mut Bits, limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let is_last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => stored(bits, &mut out, limit)?,
            1 => {
                let mut lengths = [8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                let distances = Code::new(&[5; 30])?;
                compressed(bits, &mut out, limit, &Code::new(&lengths)?, &distances)?;
            }
            2 => {
                let (literals, distances) = dynamic_codes(bits)?;
                compressed(bits, &mut out, limit, &literals, &distances)?;
            }
            _ => return Err(INVALID),
        }
        if is_last {
            return Ok(out);
        }
    }
}

fn check_size(size: usize, limit: usize) -> Result<()> {
    match size <= limit {
        true => Ok(()),
        false => Err(Error::Invalid("size of zlib data")),
    }
}

fn stored(bits: &mut Bits, out: &mut Vec<u8>, limit: usize) -> Result<()> {
    bits.take(bits.count % 8)?;
    let size = bits.take(16)?;
    if bits.take(16)? != size ^ 0xffff {
        return Err(INVALID);
    }
    // No bits are left over here, because at most 16 were asked for at a time.
    let (part, rest) = bits.data.split_at_checked(size as usize).ok_or(INVALID)?;
    check_size(out.len() + part.len(), limit)?;
    out.extend_from_slice(part);
    bits.data = rest;
    Ok(())
}

/// Reads the codes for literals and lengths, and for distances.
fn dynamic_codes(bits: &mut Bits) -> Result<(Code, Code)> {
    let literal_count = bits.take(5)? as usize + 257;
    let distance_count = bits.take(5)? as usize + 1;
    let length_count = bits.take(4)? as usize + 4;
    if literal_count > 286 || distance_count > 30 {
        return Err(INVALID);
    }
    let mut code_lengths = [0; 19];
    for &place in &CODE_LENGTH_ORDER[..length_count] {
        code_lengths[place] = bits.take(3)? as u8;
    }
    let code = Code::new(&code_lengths)?;
    let total = literal_count + distance_count;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        let (length, count) = match code.decode(bits)? {
            16 => {
                let &last = lengths.last().ok_or(INVALID)?;
                (last, 3 + bits.take(2)?)
            }
            17 => (0, 3 + bits.take(3)?),
            18 => (0, 11 + bits.take(7)?),
            length => (length as u8, 1),
        };
        lengths.extend((0..count).map(|_| length));
    }
    if lengths.len() > total {
        return Err(INVALID);
    }
    let (literals, distances) = lengths.split_at(literal_count);
    Ok((Code::new(literals)?, Code::new(distances)?))
}

fn compressed(
    bits: &mut Bits,
    out: &mut Vec<u8>,
    limit: usize,
    literals: &Code,
    distances: &Code,
) -> Result<()> {
    const END: usize = 256;
    loop {
        let symbol = literals.decode(bits)?;
        if symbol < END {
            check_size(out.len() + 1, limit)?;
            out.push(symbol as u8);
            continue;
        }
        if symbol == END {
            return Ok(());
        }
        let &(length, extra) = LENGTHS.get(symbol - END - 1).ok_or(INVALID)?;
        let length = usize::from(length) + bits.take(extra.into())? as usize;
        // Distances have two symbols for each number of extra bits.
        let symbol = distances.decode(bits)? as u32;
        let distance = match symbol {
            0..4 => symbol + 1,
            _ => {
                let extra = symbol / 2 - 1;
                ((2 + symbol % 2) << extra) + 1 + bits.take(extra)?
            }
        };
        let start = out.len().checked_sub(distance as usize).ok_or(INVALID)?;
        check_size(out.len() + length, limit)?;
        for at in start..start + length {
            out.push(out[at]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Calypso Calypso Calypso", compressed with fixed codes.
    const FIXED: [u8; 18] = [
        0x78, 0x01, 0x73, 0x4e, 0xcc, 0xa9, 0x2c, 0x28, 0xce, 0x57, 0x70, 0x46, 0xa5, 0x01, 0x67,
        0xdf, 0x08, 0xd2,
    ];

    /// The text that `numbers()` returns, compressed by zlib at level 9.
    const DYNAMIC: &[u8] = include_bytes!("../tests/data/numbers.zlib");

    fn numbers() -> Vec<u8> {
        let numbers = (0..1000).map(|n: u32| (n * n).to_string());
        numbers.collect::<Vec<_>>().join(" ").into_bytes()
    }

    #[test]
    fn fixed_codes() {
        assert_eq!(zlib(&FIXED, 100).unwrap(), b"Calypso Calypso Calypso");
        assert!(zlib(&FIXED, 22).is_err());
    }

    #[test]
    fn dynamic_codes() {
        assert_eq!(zlib(DYNAMIC, 10_000).unwrap(), numbers());
    }

    #[test]
    fn stored_data() {
        let mut data = vec![0x78, 0x01, 1, 3, 0, 0xfc, 0xff, b'a', b'b', b'c'];
        data.extend(0x024d_0127u32.to_be_bytes());
        assert_eq!(zlib(&data, 3).unwrap(), b"abc");
        assert!(zlib(&data, 2).is_err());
        data[8] = b'x';
        assert!(zlib(&data, 3).is_err());
    }

    #[test]
    fn damaged_data() {
        for end in 0..FIXED.len() {
            assert!(zlib(&FIXED[..end], 100).is_err());
        }
        // Not every byte, because that takes long and the checksum is weak: it
        // misses three of all possible errors here.
        for at in (0..DYNAMIC.len()).step_by(5) {
            for bit in 0..8 {
                let mut data = DYNAMIC.to_vec();
                data[at] ^= 1 << bit;
                // Unused bits before the checksum may change.
                if let Ok(out) = zlib(&data, 10_000) {
                    assert_eq!(out, numbers());
                }
            }
        }
    }
}
