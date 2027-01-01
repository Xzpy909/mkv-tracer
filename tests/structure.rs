//! Reads files made for these tests, with features that common programs do not
//! write, and with damage in certain places.

mod common;

use std::io::{self, Cursor, Read, Seek, SeekFrom};

use common::*;
use mkv_tracer::{Error, MkvFile};

const VIDEO: u64 = 1;
const AUDIO: u64 = 2;
const KEY: u8 = 0x80;

fn video() -> Vec<u8> {
    master(TRACKS, &[track(1, VIDEO, "V_VP8", &[])])
}

fn data(file: Vec<u8>) -> Vec<Vec<u8>> {
    let frames = frames(&mut open(file));
    frames.into_iter().map(|frame| frame.into_data()).collect()
}

#[test]
fn lacing() {
    let default_duration = unsigned(0x23e383, 24_000_000);
    let tracks = master(
        TRACKS,
        &[
            track(1, AUDIO, "A_AC3", &[default_duration]),
            track(2, AUDIO, "A_AAC", &[]),
        ],
    );
    let group = master(
        BLOCK_GROUP,
        &[
            element(BLOCK, &block(2, 5, 2, &[2, 1, 2, b'a', b'b', b'b', b'c'])),
            unsigned(0x9b, 10),
        ],
    );
    let cluster = cluster(
        100,
        &[
            simple_block(1, 0, 4, &[1, b'a', b'b', b'c', b'd']),
            simple_block(2, 0, 6, &[2, 0x81, 0xc0, b'a', b'b', b'b', b'c']),
            group,
        ],
    );
    let frames = frames(&mut open(file(&[tracks, cluster])));
    let found: Vec<_> = frames
        .iter()
        .map(|frame| {
            let micros = |time: Option<i64>| time.map(|time| time / 1000);
            let data = std::str::from_utf8(frame.data()).unwrap();
            (data, micros(frame.time()), micros(frame.duration()))
        })
        .collect();
    assert_eq!(
        found,
        [
            ("ab", Some(100_000), Some(24_000)),
            ("cd", Some(124_000), Some(24_000)),
            ("a", Some(100_000), None),
            ("bb", None, None),
            ("c", None, None),
            ("a", Some(105_000), Some(3_333)),
            ("bb", Some(108_333), Some(3_333)),
            ("c", Some(111_666), Some(3_333)),
        ]
    );
}

fn compression(order: u64, algorithm: u64, settings: &[u8]) -> Vec<u8> {
    let compression = [unsigned(0x4254, algorithm), element(0x4255, settings)];
    let encoding = [
        unsigned(0x5031, order),
        // Frames and the codec configuration.
        unsigned(0x5032, 3),
        master(0x5034, &compression),
    ];
    master(0x6240, &encoding)
}

#[test]
fn encodings_are_undone_in_order() {
    // "bc" as zlib data without its first two bytes.
    let packed = [1, 2, 0, 0xfd, 0xff, b'b', b'c', 0x01, 0x29, 0x00, 0xc6];
    let encodings = [
        compression(0, 3, b"a"),
        compression(2, 3, &[0x78, 0x01]),
        compression(1, 0, &[]),
    ];
    let more = [element(0x63a2, &packed), master(0x6d80, &encodings)];
    let tracks = master(TRACKS, &[track(1, VIDEO, "V_VP8", &more)]);
    let block = simple_block(1, 0, KEY, &packed);
    let file = file(&[tracks, cluster(0, &[block])]);
    let private = open(file.clone()).tracks()[0].codec_private.clone();
    assert_eq!(private.unwrap(), b"abc");
    assert_eq!(data(file), [b"abc"]);
}

#[test]
fn encrypted_tracks_are_left_out() {
    let encryption = master(0x6240, &[unsigned(0x5033, 1)]);
    let encrypted = track(1, VIDEO, "V_VP8", &[master(0x6d80, &[encryption])]);
    let tracks = master(TRACKS, &[encrypted, track(2, AUDIO, "A_OPUS", &[])]);
    let blocks = [
        simple_block(1, 0, KEY, b"secret"),
        simple_block(2, 0, KEY, b"open"),
        // There is no such track.
        simple_block(3, 0, KEY, b"unknown"),
    ];
    let file = file(&[tracks, cluster(0, &blocks)]);
    let tracks = open(file.clone()).tracks().to_vec();
    assert_eq!(tracks[0].unsupported, Some("encrypted"));
    assert_eq!(tracks[1].unsupported, None);
    assert_eq!(data(file), [b"open"]);
}

#[test]
fn times() {
    let info = master(INFO, &[unsigned(0x2ad7b1, 100_000)]);
    let more = [
        element(0x23314f, &0.5f32.to_be_bytes()),
        unsigned(0x56aa, 1_000_000),
    ];
    let tracks = [track(1, VIDEO, "V_VP8", &[]), track(2, AUDIO, "A_X", &more)];
    let blocks = [simple_block(1, -5, 0, b""), simple_block(2, 10, KEY, b"")];
    let cluster = cluster(50, &blocks);
    let frames = frames(&mut open(file(&[info, master(TRACKS, &tracks), cluster])));
    assert_eq!(frames[0].time(), Some(4_500_000));
    assert!(!frames[0].is_key());
    assert_eq!(frames[1].time(), Some(4_500_000));
    assert!(frames[1].is_key());
}

#[test]
fn key_frames_in_groups() {
    let group = |more: &[Vec<u8>]| {
        let mut children = vec![element(BLOCK, &block(1, 0, 0, b"x"))];
        children.extend_from_slice(more);
        master(BLOCK_GROUP, &children)
    };
    let addition = master(0xa6, &[unsigned(0xee, 4), element(0xa5, b"more")]);
    let groups = [
        group(&[element(0x75a2, &[0xff, 0x00])]),
        group(&[element(0xfb, &[0xff]), master(0x75a1, &[addition])]),
        // Nothing to read in this one.
        master(BLOCK_GROUP, &[]),
    ];
    let frames = frames(&mut open(file(&[video(), cluster(0, &groups)])));
    assert_eq!(frames.len(), 2);
    assert!(frames[0].is_key());
    assert_eq!(frames[0].discard_padding(), -256);
    assert!(!frames[1].is_key());
    assert_eq!(frames[1].additions()[0].id, 4);
    assert_eq!(frames[1].additions()[0].data, b"more");
}

#[test]
fn unknown_sizes_and_a_second_file() {
    let mut file = ebml_header("webm");
    file.extend(header(SEGMENT, None));
    file.extend(video());
    for time in [0, 10] {
        file.extend(header(CLUSTER, None));
        file.extend(unsigned(0xe7, time));
        file.extend(simple_block(1, 1, KEY, &[time as u8]));
    }
    file.extend(master(CUES, &[]));
    let other = common::file(&[video(), cluster(0, &[simple_block(1, 0, KEY, b"other")])]);
    file.extend(other);
    let mut file = open(file);
    let found = frames(&mut file);
    let times: Vec<_> = found.iter().map(|frame| frame.time()).collect();
    assert_eq!(times, [Some(1_000_000), Some(11_000_000)]);
    file.seek(1, 12_000_000).unwrap();
    assert_eq!(frames(&mut file).len(), 1);
}

#[test]
fn parts_after_the_clusters() {
    let clusters = cluster(0, &[simple_block(1, 0, KEY, b"x")]);
    let info = master(INFO, &[element(0x7ba9, b"Whiplash")]);
    // The size of this does not depend on the positions in it.
    let seek_head = |positions: [usize; 2]| {
        let seeks = positions.map(|position| {
            // The ID is not needed.
            master(0x4dbb, &[unsigned(0x53ac, position as u64)])
        });
        master(SEEK_HEAD, &seeks)
    };
    let start = seek_head([0, 0]).len() + clusters.len();
    let positions = [start, start + info.len()];
    let file = file(&[seek_head(positions), clusters, info, video()]);
    assert_eq!(open(file.clone()).info().title.as_deref(), Some("Whiplash"));
    assert_eq!(data(file), [b"x"]);
}

/// Three clusters with one frame each.
fn clusters() -> [Vec<u8>; 3] {
    [0, 1, 2].map(|n| cluster(n * 100, &[simple_block(1, 0, KEY, &[n as u8; 20])]))
}

#[test]
fn damaged_clusters() {
    let clusters = clusters();
    let good = file(&[video(), clusters.concat()]);
    let second = good.len() - 2 * clusters[1].len();
    // The ID and the size of the block, and the size of the cluster.
    let block = second + 12 + 17;
    let damage = [
        (block, 0, 1),
        (block + 1, 0, 1),
        (block + 7, 1, 1),
        // The next cluster is found all the same.
        (second + 9, 1, 0),
    ];
    for (at, value, expected) in damage {
        let mut bad = good.clone();
        bad[at] = value;
        let (frames, errors) = read_all(&mut open(bad));
        assert_eq!(errors, expected, "{at}");
        assert_eq!(frames.len(), 3 - errors, "{at}");
        assert_eq!(frames.first().unwrap().data(), [0; 20], "{at}");
        assert_eq!(frames.last().unwrap().data(), [2; 20], "{at}");
    }
}

#[test]
fn damaged_lacing_loses_one_block() {
    let blocks = [
        simple_block(1, 0, KEY, b"a"),
        simple_block(1, 1, KEY | 2, &[1, 200, b'b']),
        simple_block(1, 2, KEY, b"c"),
    ];
    let file = file(&[video(), cluster(0, &blocks)]);
    let (frames, errors) = read_all(&mut open(file));
    assert_eq!(errors, 1);
    assert_eq!(frames.len(), 2);
}

#[test]
fn files_cut_anywhere() {
    let good = file(&[video(), clusters().concat()]);
    let mut last = 0;
    for end in 0..=good.len() {
        let count = match MkvFile::open(Cursor::new(good[..end].to_vec())) {
            Ok(mut file) => read_all(&mut file).0.len(),
            Err(Error::Io(error)) => panic!("{error}"),
            Err(_) => 0,
        };
        assert!(count >= last, "{end}");
        last = count;
    }
    assert_eq!(last, 3);
}

#[test]
fn damage_before_the_clusters() {
    let info = master(INFO, &[element(0x7ba9, b"Whiplash")]);
    let good = file(&[info, video(), clusters().concat()]);
    let start = ebml_header("matroska").len() + 12;
    // The ID and the size of `Info`.
    for at in [start, start + 4] {
        let mut bad = good.clone();
        bad[at] = 0;
        assert_eq!(data(bad).len(), 3, "{at}");
    }
}

#[test]
fn wrong_index() {
    let positions = master(0xb7, &[unsigned(0xf7, 1), unsigned(0xf1, 12_345)]);
    let cues = master(CUES, &[master(0xbb, &[unsigned(0xb3, 0), positions])]);
    let mut file = open(file(&[video(), cues, clusters().concat()]));
    file.seek(1, 150_000_000).unwrap();
    let frames = frames(&mut file);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].time(), Some(100_000_000));
}

#[test]
fn seeking_and_choosing_tracks() {
    let tracks = [
        track(1, VIDEO, "V_VP8", &[]),
        track(2, AUDIO, "A_AAC", &[]),
        track(3, VIDEO, "V_VP8", &[]),
    ];
    let first = [simple_block(1, 0, KEY, b"a"), simple_block(2, 0, 0, b"b")];
    let second = [
        simple_block(3, 0, 0, b"c"),
        simple_block(2, 0, 0, b"d"),
        simple_block(1, 0, 0, b"e"),
        simple_block(1, 10, KEY, b"f"),
        simple_block(3, 10, KEY, b"g"),
    ];
    let clusters = [cluster(0, &first), cluster(100, &second)].concat();
    let mut file = open(file(&[master(TRACKS, &tracks), clusters]));
    let mut after = |track, time: i64| {
        file.seek(track, time * 1_000_000).unwrap();
        let frames = frames(&mut file).into_iter();
        let data = frames.flat_map(|frame| frame.into_data());
        String::from_utf8(data.collect()).unwrap()
    };
    assert_eq!(after(1, 110), "dfg");
    assert_eq!(after(1, 109), "abdefg");
    assert_eq!(after(2, 100), "dfg");
    assert_eq!(after(3, 0), "abdefg");
    assert!(matches!(file.seek(9, 0), Err(Error::UnknownTrack(9))));

    file.select_tracks(|track| track.number == 2);
    file.seek(1, 0).unwrap();
    assert_eq!(frames(&mut file).len(), 2);
}

/// Large enough that seeking does not go through all clusters.
#[test]
fn seeking_in_a_large_file_without_index() {
    let tracks = [track(1, VIDEO, "V_VP8", &[]), track(2, VIDEO, "V_VP8", &[])];
    let mut file = ebml_header("matroska");
    file.extend(header(SEGMENT, None));
    file.extend(master(TRACKS, &tracks));
    // Looks like a cluster, with a time that is far too late.
    let decoy = [header(CLUSTER, None), b"\xe7\x83\xff\xff".to_vec()].concat();
    let data = decoy.repeat(30_000 / decoy.len());
    for n in 0..800 {
        // Every other cluster has a size.
        let blocks = [
            simple_block(1, 0, KEY, &data),
            simple_block(1, 5, 0, &data),
            // Only one key frame, near the start.
            simple_block(2, 5, if n == 3 { KEY } else { 0 }, b"x"),
        ];
        match n % 2 {
            0 => file.extend(cluster(n * 10, &blocks)),
            _ => {
                file.extend(header(CLUSTER, None));
                file.extend(unsigned(0xe7, n * 10));
                file.extend(blocks.concat());
            }
        }
    }
    let mut file = open(file);
    let mut after = |track, time: i64| {
        file.seek(track, time * 1_000_000).unwrap();
        loop {
            let frame = file.next_frame().unwrap().unwrap();
            if frame.track() == track {
                assert!(frame.is_key());
                return frame.time().unwrap() / 1_000_000;
            }
        }
    };
    for time in [0, 9, 10, 2345, 4000, 7985, 7990, 100_000] {
        assert_eq!(after(1, time), (time / 10 * 10).min(7990), "{time}");
    }
    assert_eq!(after(2, 7995), 35);
    assert_eq!(after(2, 0), 35);
}

#[test]
fn other_formats() {
    let is_unknown = |data: Vec<u8>| {
        let result = MkvFile::open(Cursor::new(data));
        matches!(result, Err(Error::UnknownFormat))
    };
    assert!(is_unknown(vec![]));
    assert!(is_unknown(b"RIFF\0\0\0\0WAVE".to_vec()));
    assert!(is_unknown([ebml_header("other"), video()].concat()));
}

/// Fails to read once in a while.
struct Unreliable {
    inner: Cursor<Vec<u8>>,
    countdown: u32,
}

impl Read for Unreliable {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.countdown == 0 {
            self.countdown = 3;
            return Err(io::Error::other("unplugged"));
        }
        self.countdown -= 1;
        // Little by little, so that there is much to go wrong.
        let count = buffer.len().min(50);
        self.inner.read(&mut buffer[..count])
    }
}

impl Seek for Unreliable {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.inner.seek(position)
    }
}

#[test]
fn reading_goes_on_after_a_failure() {
    let file = file(&[video(), clusters().concat()]);
    for countdown in 0..20 {
        let reader = Unreliable {
            inner: Cursor::new(file.clone()),
            countdown,
        };
        let Ok(mut file) = MkvFile::open(reader) else {
            continue;
        };
        let mut found = Vec::new();
        for _ in 0..1000 {
            match file.next_frame() {
                Ok(Some(frame)) => found.push(frame.data()[0]),
                Ok(None) => break,
                Err(Error::Io(_)) => {}
                Err(error) => panic!("{error}"),
            }
        }
        assert_eq!(found, [0, 1, 2]);
    }
}

/// Each frame as track, time, duration, key flag and size, or `None` for an error.
type Known = Option<(u64, Option<i64>, Option<i64>, bool, u64)>;

fn known(file: &[u8], is_read: impl Fn(usize) -> bool) -> Vec<Known> {
    let Ok(mut file) = MkvFile::open(Cursor::new(file.to_vec())) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for count in 0..1000 {
        let next = if is_read(count) {
            file.next_frame().map(|frame| {
                let size = |f: &mkv_tracer::Frame| f.data().len() as u64;
                frame.map(|f| (f.track(), f.time(), f.duration(), f.is_key(), size(&f)))
            })
        } else {
            let info = file.next_frame_info();
            info.map(|info| info.map(|f| (f.track, f.time, f.duration, f.is_key, f.size)))
        };
        match next {
            Ok(Some(frame)) => found.push(Some(frame)),
            Ok(None) => return found,
            Err(_) => found.push(None),
        }
    }
    panic!("no end");
}

#[test]
fn frames_without_their_data() {
    let stripped = master(0x6d80, &[compression(0, 3, b"abc")]);
    let more = [unsigned(0x23e383, 24_000_000), unsigned(0x56aa, 1_000_000)];
    let tracks = [
        track(1, VIDEO, "V_VP8", &more),
        track(2, AUDIO, "A_AC3", &[]),
        track(3, VIDEO, "V_VP8", &[stripped]),
    ];
    let group = master(
        BLOCK_GROUP,
        &[
            element(BLOCK, &block(1, 9, 0, b"grouped")),
            unsigned(0x9b, 10),
        ],
    );
    let blocks = [
        simple_block(1, 0, KEY, &[7; 3000]),
        simple_block(2, 0, KEY | 4, &[1, b'a', b'b', b'c', b'd']),
        simple_block(3, 0, 0, b"def"),
        group,
        // Damaged lacing.
        simple_block(2, 1, KEY | 2, &[1, 200, b'b']),
        simple_block(1, 20, 8, b"last"),
    ];
    let good = file(&[
        master(TRACKS, &tracks),
        cluster(50, &blocks),
        cluster(90, &blocks),
    ]);
    let all = known(&good, |_| true);
    assert_eq!(all.iter().flatten().count(), 12);
    assert_eq!(all[3].unwrap().4, 6);
    assert_eq!(known(&good, |_| false), all);
    assert_eq!(known(&good, |count| count % 2 == 0), all);
    for end in 0..good.len() {
        let cut = &good[..end];
        assert_eq!(known(cut, |_| false), known(cut, |_| true), "{end}");
    }
}

#[test]
fn skips_what_is_not_needed() {
    struct Counting(Cursor<Vec<u8>>, std::rc::Rc<std::cell::Cell<usize>>);
    impl Read for Counting {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = self.0.read(buffer)?;
            self.1.set(self.1.get() + count);
            Ok(count)
        }
    }
    impl Seek for Counting {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.0.seek(position)
        }
    }
    let blocks: Vec<_> = (0..20)
        .map(|n| simple_block(1, n, KEY, &[0; 100_000]))
        .collect();
    let file = file(&[video(), cluster(0, &blocks)]);
    let count = std::rc::Rc::default();
    let mut file = MkvFile::open(Counting(Cursor::new(file), std::rc::Rc::clone(&count))).unwrap();
    let mut size = 0;
    while let Some(info) = file.next_frame_info().unwrap() {
        size += info.size;
    }
    assert_eq!(size, 2_000_000);
    assert!(count.get() < 200_000, "{}", count.get());
}
