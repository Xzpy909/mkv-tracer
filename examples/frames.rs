//! Lists the tracks and frames of a file.
//!
//! ```sh
//! cargo run --release --example frames -- clip.mkv
//! ```
//!
//! With a time in seconds as a second argument, it starts there. With `-q`
//! instead, it only counts the frames.

use std::error::Error;
use std::fs::File;

use mkv_tracer::MkvFile;

fn seconds(time: Option<i64>) -> String {
    time.map_or("?".into(), |time| format!("{:.6}", time as f64 / 1e9))
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("give a file")?;
    let option = args.next();
    let is_quiet = option.as_deref() == Some("-q");
    let mut file = MkvFile::open(File::open(path)?)?;
    println!("duration {}", seconds(file.info().duration));
    for track in file.tracks() {
        println!(
            "track {}: {:?} {} {}{}",
            track.number,
            track.kind,
            track.codec_id,
            track.language,
            match track.unsupported {
                Some(reason) => format!(", {reason}"),
                None => String::new(),
            }
        );
    }
    if let Some(start) = option.filter(|_| !is_quiet) {
        let track = file.tracks().first().ok_or("no tracks")?.number;
        file.seek(track, (start.parse::<f64>()? * 1e9) as i64)?;
    }
    let mut count = 0;
    let mut size = 0;
    loop {
        let frame = match file.next_frame() {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(mkv_tracer::Error::Io(error)) => return Err(error.into()),
            Err(error) => {
                println!("{error}");
                continue;
            }
        };
        count += 1;
        size += frame.data().len();
        if !is_quiet {
            println!(
                "{} {} {} {}{}",
                frame.track(),
                seconds(frame.time()),
                seconds(frame.duration()),
                frame.data().len(),
                if frame.is_key() { " key" } else { "" },
            );
        }
    }
    println!("{count} frames, {size} bytes");
    Ok(())
}
