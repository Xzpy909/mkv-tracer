//! Measures how fast files are opened, read and searched, and how much is
//! asked of the disk for that.
//!
//! ```sh
//! cargo run --release --example bench -- clip.mkv
//! ```
//!
//! Run it twice: the first time, the file may not be in memory yet.

use std::cell::Cell;
use std::error::Error;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mkv_tracer::MkvFile;

#[derive(Default)]
struct Counts {
    reads: Cell<u64>,
    seeks: Cell<u64>,
    bytes: Cell<u64>,
}

struct Counted {
    file: File,
    counts: Rc<Counts>,
}

impl Read for Counted {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(buffer)?;
        self.counts.reads.set(self.counts.reads.get() + 1);
        self.counts
            .bytes
            .set(self.counts.bytes.get() + count as u64);
        Ok(count)
    }
}

impl Seek for Counted {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.counts.seeks.set(self.counts.seeks.get() + 1);
        self.file.seek(position)
    }
}

/// Runs something several times and prints the shortest time and the counts of
/// one run.
fn measure(
    name: &str,
    counts: &Counts,
    mut run: impl FnMut() -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    let mut best = Duration::MAX;
    for _ in 0..5 {
        counts.reads.set(0);
        counts.seeks.set(0);
        counts.bytes.set(0);
        let start = Instant::now();
        run()?;
        best = best.min(start.elapsed());
    }
    println!(
        "{name:12} {:10.3} ms {:8} reads {:8} seeks {:10.1} MB",
        best.as_secs_f64() * 1e3,
        counts.reads.get(),
        counts.seeks.get(),
        counts.bytes.get() as f64 / 1e6,
    );
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args().nth(1).ok_or("give a file")?;
    let counts = Rc::new(Counts::default());
    let open = || -> Result<MkvFile<Counted>, Box<dyn Error>> {
        Ok(MkvFile::open(Counted {
            file: File::open(&path)?,
            counts: counts.clone(),
        })?)
    };
    measure("open", &counts, || open().map(drop))?;
    let tracks: Vec<_> = open()?.tracks().iter().map(|t| t.number).collect();
    let mut length = 0;
    measure("read all", &counts, || {
        let mut file = open()?;
        while let Some(frame) = file.next_frame()? {
            length = length.max(frame.time().unwrap_or(0));
        }
        Ok(())
    })?;
    measure("find all", &counts, || {
        let mut file = open()?;
        while file.next_frame_info()?.is_some() {}
        Ok(())
    })?;
    for &track in &tracks {
        measure(&format!("read {track}"), &counts, || {
            let mut file = open()?;
            file.select_tracks(|t| t.number == track);
            while file.next_frame()?.is_some() {}
            Ok(())
        })?;
        measure(&format!("seek {track}"), &counts, || {
            let mut file = open()?;
            file.seek(track, length / 10 * 9)?;
            file.next_frame()?;
            Ok(())
        })?;
        // Dragging the slider of a player.
        measure(&format!("20 seeks {track}"), &counts, || {
            let mut file = open()?;
            for step in 0..20 {
                file.seek(track, length / 20 * (step * 7 % 20))?;
                file.next_frame()?;
            }
            Ok(())
        })?;
    }
    Ok(())
}
