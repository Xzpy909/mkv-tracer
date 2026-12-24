//! Reading from any place in the file.

use std::io::{ErrorKind, Read, Seek, SeekFrom};

use crate::ebml::Bytes;
use crate::error::{Error, Result};

/// More than any of the elements that are read as a whole should have, except
/// for blocks. A damaged size must not fill the memory.
const METADATA_LIMIT: u64 = 64 << 20;

/// How much to read at once after a jump, when there may be another one soon.
const MIN_READ: usize = 4 << 10;

/// How much to read at once when everything is needed. The size grows up to
/// this.
const MAX_READ: usize = 256 << 10;

/// From this size on, data is read to where it is needed, without a copy.
const DIRECT_READ: usize = 64 << 10;

pub struct Source<R> {
    reader: R,
    /// Where the reader is, unless reading failed.
    position: Option<u64>,
    /// What was read last, and where it is in the file.
    buffer: Vec<u8>,
    filled: usize,
    start: u64,
    /// How much to read next.
    read_size: usize,
    pub length: u64,
}

/// The header of an element.
#[derive(Clone, Copy)]
pub struct Element {
    pub id: u32,
    /// Where its contents start.
    pub start: u64,
    /// `None` for an unknown size.
    pub size: Option<u64>,
}

impl Element {
    /// Where the element ends, which may be after the end of the file. `None`
    /// if the element does not tell.
    pub fn end(&self) -> Option<u64> {
        self.start.checked_add(self.size?)
    }
}

impl<R: Read + Seek> Source<R> {
    pub fn new(mut reader: R) -> Result<Source<R>> {
        let length = reader.seek(SeekFrom::End(0))?;
        Ok(Source {
            reader,
            position: Some(length),
            buffer: vec![0; MAX_READ],
            filled: 0,
            start: 0,
            read_size: MIN_READ,
            length,
        })
    }

    /// The part of the buffer from a position on, which may be empty.
    fn buffered(&self, position: u64) -> &[u8] {
        let offset = position.checked_sub(self.start);
        let offset = offset.and_then(|offset| usize::try_from(offset).ok());
        let filled = &self.buffer[..self.filled];
        offset.and_then(|at| filled.get(at..)).unwrap_or(&[])
    }

    /// Moves the reader.
    fn go_to(&mut self, position: u64) -> Result<()> {
        if self.position != Some(position) {
            self.position = None;
            self.reader.seek(SeekFrom::Start(position))?;
            self.position = Some(position);
        }
        Ok(())
    }

    /// Makes sure that at least `count` bytes from a position on are in the
    /// buffer. This is for less than `MIN_READ` or `DIRECT_READ` bytes, which
    /// have to be in the file.
    fn fill(&mut self, position: u64, count: usize) -> Result<()> {
        let kept = self.buffered(position).len();
        if kept >= count {
            return Ok(());
        }
        self.buffer.copy_within(self.filled - kept..self.filled, 0);
        self.start = position;
        self.filled = kept;
        let next = position + kept as u64;
        let skipped = self.position.and_then(|from| next.checked_sub(from));
        self.read_size = match skipped {
            Some(0) => (2 * self.read_size).min(MAX_READ),
            Some(skipped) if skipped <= self.read_size as u64 => self.read_size,
            _ => MIN_READ,
        };
        self.go_to(next)?;
        let end = self.read_size.max(count);
        while self.filled < count {
            let result = self.reader.read(&mut self.buffer[self.filled..end]);
            match result {
                Ok(0) => return Err(Error::UnexpectedEnd),
                Ok(read) => {
                    self.filled += read;
                    self.position = Some(self.start + self.filled as u64);
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => {
                    self.position = None;
                    return Err(error.into());
                }
            }
        }
        Ok(())
    }

    pub fn read_at(&mut self, position: u64, buffer: &mut [u8]) -> Result<()> {
        let end = position.checked_add(buffer.len() as u64);
        let end = end.filter(|&end| end <= self.length);
        let end = end.ok_or(Error::UnexpectedEnd)?;
        let ready = self.buffered(position);
        let count = ready.len().min(buffer.len());
        let (first, rest) = buffer.split_at_mut(count);
        first.copy_from_slice(&ready[..count]);
        if rest.is_empty() {
            return Ok(());
        }
        let position = position + count as u64;
        if rest.len() < DIRECT_READ {
            self.fill(position, rest.len())?;
            rest.copy_from_slice(&self.buffer[..rest.len()]);
            return Ok(());
        }
        self.go_to(position)?;
        self.position = None;
        self.reader.read_exact(rest)?;
        self.position = Some(end);
        Ok(())
    }

    /// Reads up to `N` bytes, fewer at the end of the file or at `end`.
    pub fn start_of<const N: usize>(&mut self, start: u64, end: u64) -> Result<([u8; N], usize)> {
        let mut buffer = [0; N];
        let left = end.min(self.length).saturating_sub(start);
        let count = left.min(N as u64) as usize;
        self.read_at(start, &mut buffer[..count])?;
        Ok((buffer, count))
    }

    pub fn bytes(&mut self, start: u64, end: u64, limit: u64) -> Result<Vec<u8>> {
        if end > self.length {
            return Err(Error::UnexpectedEnd);
        }
        let size = end.saturating_sub(start);
        if size > limit {
            return Err(Error::Invalid("size of an element"));
        }
        let size = usize::try_from(size).map_err(|_| Error::Invalid("size of an element"))?;
        let mut bytes = vec![0; size];
        self.read_at(start, &mut bytes)?;
        Ok(bytes)
    }

    pub fn element(&mut self, position: u64) -> Result<Element> {
        let (header, count) = self.start_of::<12>(position, u64::MAX)?;
        let mut bytes = Bytes(&header[..count]);
        let (id, size) = bytes.element_header()?;
        Ok(Element {
            id,
            start: position + (count - bytes.0.len()) as u64,
            size,
        })
    }

    /// Takes the next element of a larger one that ends at `end`.
    pub fn child(&mut self, position: &mut u64, end: u64) -> Result<Option<Element>> {
        if *position >= end {
            return Ok(None);
        }
        let element = self.element(*position)?;
        match element.end() {
            Some(element_end) if element_end <= end => *position = element_end,
            _ => return Err(Error::Invalid("size of an element")),
        }
        Ok(Some(element))
    }

    /// Reads the contents of an element that is not a block.
    pub fn contents(&mut self, element: Element) -> Result<Vec<u8>> {
        let end = element
            .end()
            .ok_or(Error::Invalid("element of unknown size"))?;
        self.bytes(element.start, end, METADATA_LIMIT)
    }

    /// Finds the next place with a certain ID of 4 bytes, before `end`.
    pub fn find(&mut self, id: u32, mut position: u64, end: u64) -> Result<Option<u64>> {
        let end = end.min(self.length);
        while position.checked_add(4).is_some_and(|next| next <= end) {
            self.fill(position, 4)?;
            let part = self.buffered(position);
            let left = usize::try_from(end - position).unwrap_or(usize::MAX);
            let part = &part[..part.len().min(left)];
            if let Some(at) = find_bytes(part, id.to_be_bytes()) {
                return Ok(Some(position + at as u64));
            }
            position += part.len() as u64 - 3;
        }
        Ok(None)
    }
}

fn find_bytes(data: &[u8], wanted: [u8; 4]) -> Option<usize> {
    const STEP: usize = 64;
    let is_here = |part: &[u8]| part.windows(4).position(|bytes| bytes == wanted);
    let mut from = 0;
    // The compiler turns this into a comparison of many bytes at once.
    while let Some(part) = data.get(from..from + STEP + 3) {
        let mut is_candidate = false;
        for at in 0..STEP {
            is_candidate |= (part[at] == wanted[0]) & (part[at + 1] == wanted[1]);
        }
        if is_candidate {
            if let Some(at) = is_here(part) {
                return Some(from + at);
            }
        }
        from += STEP;
    }
    is_here(&data[from..]).map(|at| from + at)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn finds_ids_anywhere() {
        let id = 0x1f43_b675u32;
        for at in [0, 1, 60, 63, 64, 4092, 4093, 4094, 4095, 4096, 12285, 19996] {
            let mut data = vec![0x1f; 20_000];
            data[at..at + 4].copy_from_slice(&id.to_be_bytes());
            let mut source = Source::new(Cursor::new(data)).unwrap();
            let at = at as u64;
            assert_eq!(source.find(id, 0, u64::MAX).unwrap(), Some(at));
            assert_eq!(source.find(id, at, u64::MAX).unwrap(), Some(at));
            assert_eq!(source.find(id, at + 1, u64::MAX).unwrap(), None);
            assert_eq!(source.find(id, 0, at + 3).unwrap(), None);
        }
    }

    #[test]
    fn reads_only_inside_the_file() {
        let mut source = Source::new(Cursor::new(vec![7; 10])).unwrap();
        let mut buffer = [0; 4];
        source.read_at(6, &mut buffer).unwrap();
        source.read_at(1, &mut buffer).unwrap();
        assert!(source.read_at(7, &mut buffer).is_err());
        assert!(source.read_at(u64::MAX, &mut buffer).is_err());
        assert!(source.bytes(0, 10, 9).is_err());
        assert_eq!(source.bytes(0, 10, 10).unwrap(), [7; 10]);
    }
}
