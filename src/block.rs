//! Clusters and the blocks in them.

use std::io::{Read, Seek};

use crate::ebml::{self, Bytes, Master};
use crate::error::{Error, Result};
use crate::id;
use crate::source::{Element, Source};

/// More than any frame should have.
const BLOCK_LIMIT: u64 = 512 << 20;

/// Where a block is and what is known without its data.
pub struct Block {
    /// Where its element starts.
    pub place: u64,
    pub track: u64,
    /// The time of its cluster, if known, in units of the file.
    pub cluster_time: Option<u64>,
    /// Its own time, counted from that of the cluster in units of the track.
    pub time: i16,
    /// In units of the track.
    pub duration: Option<u64>,
    pub is_key: bool,
    pub is_invisible: bool,
    pub is_discardable: bool,
    pub discard_padding: i64,
    lacing: Lacing,
    /// Where its data starts and ends.
    data: (u64, u64),
    /// Where the contents of `BlockAdditions` start and end.
    additions: Option<(u64, u64)>,
}

/// How several frames are packed in one block.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lacing {
    None,
    Xiph,
    FixedSize,
    Ebml,
}

impl Block {
    /// The size of the only frame, or `None` if several are packed together.
    pub fn size_of_single(&self) -> Result<Option<u64>> {
        let size = self.data.1 - self.data.0;
        if size > BLOCK_LIMIT {
            return Err(Error::Invalid("size of an element"));
        }
        Ok((self.lacing == Lacing::None).then_some(size))
    }

    /// Reads the frames.
    pub fn frames<R: Read + Seek>(&self, source: &mut Source<R>) -> Result<Vec<Vec<u8>>> {
        let data = source.bytes(self.data.0, self.data.1, BLOCK_LIMIT)?;
        if self.lacing == Lacing::None {
            return Ok(vec![data]);
        }
        let mut bytes = Bytes(&data);
        let sizes = laced_sizes(&mut bytes, self.lacing)?;
        sizes
            .into_iter()
            .map(|size| Ok(bytes.take(size)?.to_vec()))
            .collect::<Result<_>>()
            .map_err(|_| LACING)
    }

    /// Reads the additions with their IDs.
    pub fn additions<R: Read + Seek>(&self, source: &mut Source<R>) -> Result<Vec<(u64, Vec<u8>)>> {
        let Some((start, end)) = self.additions else {
            return Ok(Vec::new());
        };
        let data = source.bytes(start, end, BLOCK_LIMIT)?;
        let additions = Master(&data).masters(id::BLOCK_MORE).filter_map(|more| {
            let data = more.binary(id::BLOCK_ADDITIONAL)?;
            Some((more.unsigned(id::BLOCK_ADD_ID).unwrap_or(1), data.to_vec()))
        });
        Ok(additions.collect())
    }
}

const LACING: Error = Error::Invalid("lacing");

/// Takes the sizes of the frames in a block (RFC 9559, section 10.3).
fn laced_sizes(bytes: &mut Bytes, lacing: Lacing) -> Result<Vec<usize>> {
    let count = usize::from(bytes.u8()?) + 1;
    let mut sizes = Vec::with_capacity(count);
    match lacing {
        Lacing::None => {}
        Lacing::FixedSize => {
            if bytes.0.len() % count != 0 {
                return Err(LACING);
            }
            sizes.resize(count, bytes.0.len() / count);
            return Ok(sizes);
        }
        Lacing::Xiph => {
            for _ in 1..count {
                let mut size = 0;
                loop {
                    let byte = bytes.u8()?;
                    size += usize::from(byte);
                    if byte != 255 {
                        break;
                    }
                }
                sizes.push(size);
            }
        }
        Lacing::Ebml => {
            let mut size = 0i64;
            for index in 1..count {
                size = match index {
                    1 => bytes.number()?.ok_or(LACING)? as i64,
                    _ => size.checked_add(bytes.signed_number()?).ok_or(LACING)?,
                };
                sizes.push(usize::try_from(size).map_err(|_| LACING)?);
            }
        }
    }
    // The last frame has the rest.
    let sum = sizes.iter().try_fold(0usize, |sum, &n| sum.checked_add(n));
    let rest = sum.and_then(|sum| bytes.0.len().checked_sub(sum));
    sizes.push(rest.ok_or(LACING)?);
    Ok(sizes)
}

/// The cluster that is being read.
#[derive(Clone, Copy)]
pub struct Cluster {
    /// Where its element starts.
    pub place: u64,
    /// `None` for an unknown size.
    pub end: Option<u64>,
    /// In units of the file.
    pub time: Option<u64>,
}

/// Goes through the clusters of a file.
///
/// Elements are read one after the other, whatever they are part of, because
/// clusters may not say where they end.
pub struct Walker {
    /// The next element.
    position: u64,
    cluster: Option<Cluster>,
    /// Whether something was wrong, so that the next cluster has to be found.
    is_lost: bool,
}

/// What an element was.
enum Step {
    Block(Block),
    /// It belongs to a cluster, or it is one.
    Other,
    End,
}

impl Walker {
    pub fn new(position: u64) -> Walker {
        Walker {
            position,
            cluster: None,
            is_lost: false,
        }
    }

    /// Goes back to a block, so that it comes next again.
    pub fn go_back_to(&mut self, block: &Block) {
        self.position = block.place;
    }

    /// Finds the next block. After an error that is not [`Error::Io`], the
    /// damaged part is skipped.
    pub fn next_block<R: Read + Seek>(&mut self, source: &mut Source<R>) -> Result<Option<Block>> {
        loop {
            match self.step(source)? {
                Step::Block(block) => return Ok(Some(block)),
                Step::Other => {}
                Step::End => return Ok(None),
            }
        }
    }

    /// Finds the next cluster that has a time, without reading its blocks if
    /// its size is known.
    pub fn next_cluster<R: Read + Seek>(
        &mut self,
        source: &mut Source<R>,
    ) -> Result<Option<Cluster>> {
        let last = self.cluster.map(|cluster| cluster.place);
        if let Some(end) = self.cluster.and_then(|cluster| cluster.end) {
            self.position = end;
            self.cluster = None;
        }
        loop {
            if let Step::End = self.step(source)? {
                return Ok(None);
            }
            match self.cluster {
                Some(cluster) if cluster.time.is_some() && Some(cluster.place) != last => {
                    return Ok(Some(cluster));
                }
                _ => {}
            }
        }
    }

    /// Searches for the first cluster that starts between two places, and that
    /// begins with its time as it should. Data that looks like the ID of a
    /// cluster is passed over that way.
    pub fn search<R: Read + Seek>(
        source: &mut Source<R>,
        mut from: u64,
        end: u64,
    ) -> Result<Option<Cluster>> {
        // There can be a checksum, for example, before the time.
        const MAX_STEPS: usize = 4;
        while let Some(place) = source.find(id::CLUSTER, from, end)? {
            let mut walker = Walker::new(place);
            for _ in 0..MAX_STEPS {
                match walker.step(source) {
                    Ok(Step::Other) => {}
                    Err(Error::Io(error)) => return Err(Error::Io(error)),
                    _ => break,
                }
                match walker.cluster {
                    Some(cluster) if cluster.place != place => break,
                    Some(cluster) if cluster.time.is_some() => return Ok(Some(cluster)),
                    _ => {}
                }
            }
            from = place + 1;
        }
        Ok(None)
    }

    /// The place of the last block with a condition in the cluster at `place`.
    pub fn last_in_cluster<R: Read + Seek>(
        source: &mut Source<R>,
        place: u64,
        mut is_wanted: impl FnMut(&Block) -> bool,
    ) -> Result<Option<u64>> {
        let mut found = None;
        let mut walker = Walker::new(place);
        loop {
            let step = match walker.step(source) {
                Ok(step) => step,
                Err(Error::Io(error)) => return Err(Error::Io(error)),
                // A damaged cluster is good up to where it is damaged.
                Err(_) => return Ok(found),
            };
            match (step, walker.cluster) {
                (Step::End, _) => return Ok(found),
                (_, cluster) if cluster.is_none_or(|cluster| cluster.place != place) => {
                    return Ok(found);
                }
                (Step::Block(block), _) if is_wanted(&block) => found = Some(block.place),
                _ => {}
            }
        }
    }

    fn step<R: Read + Seek>(&mut self, source: &mut Source<R>) -> Result<Step> {
        if self.is_lost {
            self.cluster = None;
            let found = source.find(id::CLUSTER, self.position, u64::MAX)?;
            self.position = found.unwrap_or(source.length);
            self.is_lost = false;
        }
        if self.position >= source.length {
            return Ok(Step::End);
        }
        let place = self.position;
        let result = self.read_element(source, place);
        match &result {
            Ok(_) => {}
            Err(Error::Io(_)) => self.position = place,
            Err(_) => {
                self.position = place + 1;
                self.is_lost = true;
            }
        }
        result
    }

    fn read_element<R: Read + Seek>(&mut self, source: &mut Source<R>, place: u64) -> Result<Step> {
        const SIZE: Error = Error::Invalid("size of an element");
        let cluster_end = self.cluster.and_then(|cluster| cluster.end);
        if cluster_end.is_some_and(|end| place >= end) {
            self.cluster = None;
        }
        let element = source.element(place)?;
        match element.id {
            id::CLUSTER => {
                self.cluster = Some(Cluster {
                    place,
                    end: element.end(),
                    time: None,
                });
                self.position = element.start;
                return Ok(Step::Other);
            }
            // Another file may follow, with other tracks.
            id::EBML | id::SEGMENT => {
                self.position = source.length;
                return Ok(Step::End);
            }
            _ => {}
        }
        let end = element.end().ok_or(SIZE)?;
        if let Some(cluster_end) = self.cluster.and_then(|cluster| cluster.end) {
            if end > cluster_end {
                return Err(SIZE);
            }
        }
        if end > source.length {
            return Err(Error::UnexpectedEnd);
        }
        let step = match element.id {
            id::TIMESTAMP => {
                let time = ebml::unsigned(&source.contents(element)?).unwrap_or(0);
                if let Some(cluster) = &mut self.cluster {
                    cluster.time = Some(time);
                }
                Step::Other
            }
            id::SIMPLE_BLOCK | id::BLOCK_GROUP => {
                let cluster = self
                    .cluster
                    .ok_or(Error::Invalid("block outside a cluster"))?;
                let block = match element.id {
                    id::SIMPLE_BLOCK => Some(Block::read(source, element.start, end)?),
                    _ => Block::read_group(source, element, end)?,
                };
                match block {
                    Some(block) => Step::Block(Block {
                        place,
                        cluster_time: cluster.time,
                        ..block
                    }),
                    None => Step::Other,
                }
            }
            _ => Step::Other,
        };
        self.position = end;
        Ok(step)
    }
}

impl Block {
    /// Reads the header of a `SimpleBlock` or `Block`.
    fn read<R: Read + Seek>(source: &mut Source<R>, start: u64, end: u64) -> Result<Block> {
        const HEADER: Error = Error::Invalid("header of a block");
        let (header, count) = source.start_of::<11>(start, end)?;
        let mut bytes = Bytes(&header[..count]);
        let track = bytes.number().map_err(|_| HEADER)?.ok_or(HEADER)?;
        let &[time_high, time_low, flags] = bytes.take(3).map_err(|_| HEADER)? else {
            return Err(HEADER);
        };
        Ok(Block {
            place: start,
            track,
            cluster_time: None,
            time: i16::from_be_bytes([time_high, time_low]),
            duration: None,
            is_key: flags & 0x80 != 0,
            is_invisible: flags & 8 != 0,
            is_discardable: flags & 1 != 0,
            discard_padding: 0,
            lacing: match flags >> 1 & 3 {
                0 => Lacing::None,
                1 => Lacing::Xiph,
                2 => Lacing::FixedSize,
                _ => Lacing::Ebml,
            },
            data: (start + (count - bytes.0.len()) as u64, end),
            additions: None,
        })
    }

    /// Reads a `BlockGroup`, except for the frames. Returns `None` if there is
    /// no block in it.
    fn read_group<R: Read + Seek>(
        source: &mut Source<R>,
        group: Element,
        end: u64,
    ) -> Result<Option<Block>> {
        let mut block = None;
        let mut has_reference = false;
        let mut duration = None;
        let mut discard_padding = 0;
        let mut additions = None;
        let mut position = group.start;
        while let Some(child) = source.child(&mut position, end)? {
            match child.id {
                id::BLOCK => block = Some(Block::read(source, child.start, position)?),
                id::REFERENCE_BLOCK => has_reference = true,
                id::BLOCK_DURATION => duration = ebml::unsigned(&source.contents(child)?),
                id::DISCARD_PADDING => {
                    discard_padding = ebml::signed(&source.contents(child)?).unwrap_or(0);
                }
                id::BLOCK_ADDITIONS => additions = Some((child.start, position)),
                _ => {}
            }
        }
        Ok(block.map(|block| Block {
            // The flags of the block only tell this in a `SimpleBlock`.
            is_key: !has_reference,
            is_discardable: false,
            duration,
            discard_padding,
            additions,
            ..block
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(data: &[u8], lacing: Lacing) -> Option<Vec<usize>> {
        laced_sizes(&mut Bytes(data), lacing).ok()
    }

    #[test]
    fn xiph_lacing() {
        let mut data = vec![2, 255, 45, 3];
        data.extend([0; 310]);
        assert_eq!(sizes(&data, Lacing::Xiph), Some(vec![300, 3, 7]));
        data.truncate(306);
        assert_eq!(sizes(&data, Lacing::Xiph), None);
        assert_eq!(sizes(&[1, 255], Lacing::Xiph), None);
    }

    #[test]
    fn ebml_lacing() {
        // The example of RFC 9559: 800, 500 and 1000 bytes.
        let mut data = vec![2, 0x43, 0x20, 0x5e, 0xd3];
        data.extend([0; 2300]);
        assert_eq!(sizes(&data, Lacing::Ebml), Some(vec![800, 500, 1000]));
        // A size below zero.
        assert_eq!(sizes(&[2, 0x81, 0x80, 0, 0], Lacing::Ebml), None);
        assert_eq!(sizes(&[1, 0x85, 0, 0], Lacing::Ebml), None);
    }

    #[test]
    fn fixed_size_lacing() {
        let mut data = vec![2];
        data.extend([0; 9]);
        assert_eq!(sizes(&data, Lacing::FixedSize), Some(vec![3; 3]));
        data.push(0);
        assert_eq!(sizes(&data, Lacing::FixedSize), None);
        assert_eq!(sizes(&[], Lacing::FixedSize), None);
    }

    #[test]
    fn one_frame_in_a_lace() {
        for lacing in [Lacing::Xiph, Lacing::FixedSize, Lacing::Ebml] {
            assert_eq!(sizes(&[0, 1, 2, 3], lacing), Some(vec![3]));
        }
    }
}
