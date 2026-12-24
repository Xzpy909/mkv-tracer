//! Writes Matroska files for tests.

#![allow(dead_code)]

use std::io::Cursor;

use mkv_tracer::{Frame, MkvFile};

pub const EBML: u32 = 0x1a45_dfa3;
pub const SEGMENT: u32 = 0x1853_8067;
pub const SEEK_HEAD: u32 = 0x114d_9b74;
pub const INFO: u32 = 0x1549_a966;
pub const TRACKS: u32 = 0x1654_ae6b;
pub const TRACK_ENTRY: u32 = 0xae;
pub const CUES: u32 = 0x1c53_bb6b;
pub const CLUSTER: u32 = 0x1f43_b675;
pub const SIMPLE_BLOCK: u32 = 0xa3;
pub const BLOCK_GROUP: u32 = 0xa0;
pub const BLOCK: u32 = 0xa1;

/// The ID and a size of 8 bytes. A size of `None` is unknown.
pub fn header(id: u32, size: Option<usize>) -> Vec<u8> {
    let mut out = id.to_be_bytes()[id.leading_zeros() as usize / 8..].to_vec();
    let size = size.map_or(0xff_ffff_ffff_ffff, |size| size as u64);
    out.extend((1 << 56 | size).to_be_bytes());
    out
}

pub fn element(id: u32, contents: &[u8]) -> Vec<u8> {
    [header(id, Some(contents.len())), contents.to_vec()].concat()
}

pub fn unsigned(id: u32, value: u64) -> Vec<u8> {
    element(id, &value.to_be_bytes())
}

pub fn master(id: u32, children: &[Vec<u8>]) -> Vec<u8> {
    element(id, &children.concat())
}

pub fn ebml_header(doc_type: &str) -> Vec<u8> {
    master(EBML, &[element(0x4282, doc_type.as_bytes())])
}

/// A `TrackEntry` with more elements after the number, kind and codec.
pub fn track(number: u64, kind: u64, codec: &str, more: &[Vec<u8>]) -> Vec<u8> {
    let mut children = vec![
        unsigned(0xd7, number),
        unsigned(0x83, kind),
        element(0x86, codec.as_bytes()),
    ];
    children.extend_from_slice(more);
    master(TRACK_ENTRY, &children)
}

/// The contents of a block. `flags` are 0x80 for key frames, and 2, 4 or 6 for
/// lacing.
pub fn block(track: u8, time: i16, flags: u8, data: &[u8]) -> Vec<u8> {
    let [high, low] = time.to_be_bytes();
    [&[0x80 | track, high, low, flags], data].concat()
}

pub fn simple_block(track: u8, time: i16, flags: u8, data: &[u8]) -> Vec<u8> {
    element(SIMPLE_BLOCK, &block(track, time, flags, data))
}

pub fn cluster(time: u64, children: &[Vec<u8>]) -> Vec<u8> {
    let mut all = vec![unsigned(0xe7, time)];
    all.extend_from_slice(children);
    master(CLUSTER, &all)
}

pub fn file(segment: &[Vec<u8>]) -> Vec<u8> {
    [ebml_header("matroska"), master(SEGMENT, segment)].concat()
}

pub fn open(data: Vec<u8>) -> MkvFile<Cursor<Vec<u8>>> {
    MkvFile::open(Cursor::new(data)).unwrap()
}

/// Reads until the end. Returns the frames and the number of errors.
pub fn read_all(file: &mut MkvFile<Cursor<Vec<u8>>>) -> (Vec<Frame>, usize) {
    let mut frames = Vec::new();
    let mut errors = 0;
    loop {
        match file.next_frame() {
            Ok(Some(frame)) => frames.push(frame),
            Ok(None) => return (frames, errors),
            Err(_) => errors += 1,
        }
    }
}

/// Reads until the end of a file without errors.
pub fn frames(file: &mut MkvFile<Cursor<Vec<u8>>>) -> Vec<Frame> {
    let (frames, errors) = read_all(file);
    assert_eq!(errors, 0);
    frames
}

/// The CRC-32 of zlib.
pub fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            crc >> 1 ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
        })
    })
}
