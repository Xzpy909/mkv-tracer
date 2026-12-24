//! Reads damaged versions of the clips in `tests/data`, to find panics, files
//! that take too long and frames that are too large. Overflow is checked with
//!
//! ```sh
//! cargo test --profile fuzz --test fuzz -- --ignored --nocapture
//! ```
//!
//! `MKV_ROUNDS` sets the number of files and `MKV_SEED` the first one's seed.
//! The seed of a file that causes a panic is printed.

use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::{env, fs, panic, thread};

use mkv_tracer::{Error, MkvFile};

struct Random(u64);

impl Random {
    fn new(seed: u64) -> Random {
        Random(seed.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) as usize % end.max(1)
    }
}

fn clips() -> Vec<Vec<u8>> {
    let names = [
        "alpha.webm",
        "clip.mkv",
        "clip.webm",
        "live.mkv",
        "merged.mkv",
    ];
    let clips = names.map(|name| fs::read(format!("tests/data/{name}")).unwrap());
    clips.to_vec()
}

fn damage(random: &mut Random, data: &mut Vec<u8>) {
    // Most of what matters is in the first kilobyte.
    let end = match random.below(2) {
        0 => data.len().min(1000),
        _ => data.len(),
    };
    let at = random.below(end);
    let count = random.below(40).min(data.len() - at);
    match random.below(10) {
        0 => data.truncate(at),
        1 => drop(data.drain(at..at + count)),
        2 => {
            let from = random.below(data.len() - count);
            let part = data[from..from + count].to_vec();
            data.splice(at..at, part);
        }
        3 => data[at] = 255,
        4 => data[at..at + count].fill(0),
        5 | 6 => data[at] = random.below(256) as u8,
        _ => data[at] ^= 1 << random.below(8),
    }
    if data.is_empty() {
        data.push(0);
    }
}

fn read_some(random: &mut Random, data: Vec<u8>) {
    let size = data.len();
    let mut file = match MkvFile::open(Cursor::new(data)) {
        Ok(file) => file,
        Err(Error::Io(error)) => panic!("{error}"),
        Err(_) => return,
    };
    for attachment in file.attachments().to_vec() {
        let _ = file.read_attachment(&attachment);
    }
    let tracks: Vec<_> = file.tracks().iter().map(|track| track.number).collect();
    for _ in 0..3 {
        // Each error skips at least a byte, and each block has at most 256
        // frames.
        let mut errors = 0;
        let mut frames = 0;
        loop {
            match file.next_frame() {
                Ok(Some(_)) => frames += 1,
                Ok(None) => break,
                Err(Error::Io(error)) => panic!("{error}"),
                Err(_) => errors += 1,
            }
            assert!(errors <= size && frames <= 256 * size, "no end");
        }
        if let Some(&track) = tracks.get(random.below(tracks.len())) {
            let time = random.below(2500) as i64 * 1_000_000;
            if let Err(Error::Io(error)) = file.seek(track, time) {
                panic!("{error}");
            }
        }
    }
}

fn round(seed: u64, clips: &[Vec<u8>]) -> Duration {
    let mut random = Random::new(seed);
    let mut data = clips[random.below(clips.len())].clone();
    for _ in 0..1 + random.below(8) {
        damage(&mut random, &mut data);
    }
    let start = Instant::now();
    let result = panic::catch_unwind(move || read_some(&mut random, data));
    if let Err(error) = result {
        eprintln!("seed {seed}");
        panic::resume_unwind(error);
    }
    start.elapsed()
}

#[test]
fn a_few_damaged_files() {
    let clips = clips();
    for seed in 0..1000 {
        round(seed, &clips);
    }
}

#[test]
#[ignore = "takes long"]
fn many_damaged_files() {
    let setting = |name| env::var(name).ok().map(|value| value.parse().unwrap());
    let rounds: u64 = setting("MKV_ROUNDS").unwrap_or(1_000_000);
    let first: u64 = setting("MKV_SEED").unwrap_or(0);
    let clips = clips();
    let next = AtomicU64::new(first);
    let slowest = thread::scope(|scope| {
        let work = || {
            let mut slowest = (Duration::ZERO, 0);
            loop {
                let seed = next.fetch_add(1, Ordering::Relaxed);
                if seed >= first + rounds {
                    return slowest;
                }
                slowest = slowest.max((round(seed, &clips), seed));
            }
        };
        let count = thread::available_parallelism().map_or(1, |count| count.get());
        let threads: Vec<_> = (0..count).map(|_| scope.spawn(work)).collect();
        let results = threads.into_iter().map(|thread| thread.join().unwrap());
        results.max().unwrap()
    });
    println!("slowest: {:?} (seed {})", slowest.0, slowest.1);
    assert!(slowest.0 < Duration::from_secs(1), "too slow");
}
