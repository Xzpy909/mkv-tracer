//! Reading from any place in the file.

use std::io::{BufReader, Read, Seek, SeekFrom};

use crate::ebml::Bytes;
use crate::error::{Error, Result};

/// More than any of the elements that are read as a whole should have, except
/// for blocks. A damaged size must not fill the memory.
const METADATA_LIMIT: u64 = 64 << 20;

pub struct Source<R> {
    reader: BufReader<R>,
    /// Where the reader is, unless reading failed.
    position: Option<u64>,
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
            reader: BufReader::new(reader),
            position: None,
            length,
        })
    }

    pub fn read_at(&mut self, position: u64, buffer: &mut [u8]) -> Result<()> {
        let end = position.checked_add(buffer.len() as u64);
        if end.is_none_or(|end| end > self.length) {
            return Err(Error::UnexpectedEnd);
        }
        match self.position.take() {
            Some(from) if from == position => {}
            Some(from) => {
                // Both are at most the length of a file, which fits in an i64.
                let distance = position as i64 - from as i64;
                self.reader.seek_relative(distance)?;
            }
            None => {
                self.reader.seek(SeekFrom::Start(position))?;
            }
        }
        self.reader.read_exact(buffer)?;
        self.position = end;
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
        let id = id.to_be_bytes();
        let end = end.min(self.length);
        while position + 4 <= end {
            let (buffer, count) = self.start_of::<8192>(position, end)?;
            // Looking for one byte first is much faster.
            let mut from = 0;
            while let Some(at) = buffer[from..count].iter().position(|&byte| byte == id[0]) {
                if buffer[from + at..count].starts_with(&id) {
                    return Ok(Some(position + (from + at) as u64));
                }
                from += at + 1;
            }
            position += count as u64 - 3;
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn finds_ids_anywhere() {
        let id = 0x1f43_b675u32;
        for at in [0, 1, 8188, 8189, 8190, 8191, 8192, 16381, 19996] {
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
