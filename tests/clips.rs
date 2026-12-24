//! Compares the frames of the clips in `tests/data` with what ffprobe says.

mod common;

use std::fs;
use std::io::Cursor;
use std::time::UNIX_EPOCH;

use common::{crc32, frames, open};
use mkv_tracer::{Frame, MkvFile, TrackKind};

fn clip(name: &str) -> MkvFile<Cursor<Vec<u8>>> {
    open(fs::read(format!("tests/data/{name}")).unwrap())
}

/// Milliseconds as FFmpeg has them, which knows no fractions of them.
fn is_near(time: Option<i64>, expected: &str) -> bool {
    let time = time.unwrap() as f64 / 1e6;
    (time - expected.parse::<f64>().unwrap()).abs() <= 1.0
}

fn compare(name: &str) {
    let mut file = clip(name);
    let frames = frames(&mut file);
    let list = fs::read_to_string(format!("tests/data/{name}.frames")).unwrap();
    assert_eq!(frames.len(), list.lines().count());
    for (frame, line) in frames.iter().zip(list.lines()) {
        let fields: Vec<&str> = line.split(',').collect();
        let index = file.tracks().iter().position(|t| t.number == frame.track());
        assert_eq!(index.unwrap().to_string(), fields[0], "{line}");
        assert!(is_near(frame.time(), fields[1]), "{line}: {frame:?}");
        // FFmpeg works out durations that the file does not have.
        if let Some(duration) = frame.duration() {
            assert!(is_near(Some(duration), fields[2]), "{line}: {frame:?}");
        }
        assert_eq!(frame.data().len().to_string(), fields[3], "{line}");
        assert_eq!(frame.is_key(), fields[4].starts_with('K'), "{line}");
        assert_eq!(format!("{:08x}", crc32(frame.data())), fields[5], "{line}");
    }
}

#[test]
fn h264_and_aac() {
    compare("clip.mkv");
    let file = clip("clip.mkv");
    assert!(!file.is_webm());
    let [video, audio] = file.tracks() else {
        panic!("wrong number of tracks");
    };
    assert_eq!(video.kind, TrackKind::Video);
    assert_eq!(video.codec_id, "V_MPEG4/ISO/AVC");
    // Version 1 of the configuration, High profile.
    assert_eq!(video.codec_private.as_ref().unwrap()[..2], [1, 100]);
    let details = video.video.as_ref().unwrap();
    assert_eq!((details.pixel_width, details.pixel_height), (64, 48));
    assert_eq!(details.display_width, Some(64));
    assert_eq!(audio.kind, TrackKind::Audio);
    let details = audio.audio.as_ref().unwrap();
    assert_eq!((details.sample_rate, details.channels), (48000.0, 1));
}

#[test]
fn live_recording() {
    compare("live.mkv");
    assert_eq!(clip("live.mkv").info().duration, None);
}

#[test]
fn vp9_and_opus() {
    compare("clip.webm");
    let file = clip("clip.webm");
    assert!(file.is_webm());
    let opus = &file.tracks()[1];
    assert_eq!(opus.codec_private.as_ref().unwrap()[..8], *b"OpusHead");
    assert_eq!(opus.codec_delay, 6_500_000);
    assert_eq!(opus.seek_pre_roll, 80_000_000);
}

#[test]
fn vp8_with_transparency() {
    compare("alpha.webm");
    let mut file = clip("alpha.webm");
    assert!(file.tracks()[0].video.as_ref().unwrap().has_alpha);
    for frame in frames(&mut file) {
        let [alpha] = frame.additions() else {
            panic!("no transparency");
        };
        assert_eq!(alpha.id, 1);
        assert!(!alpha.data.is_empty());
    }
}

#[test]
fn made_by_mkvmerge() {
    compare("merged.mkv");
    let mut file = clip("merged.mkv");
    let info = file.info();
    assert_eq!(info.title.as_deref(), Some("Moonforge"));
    assert_eq!(info.duration, Some(2_040_000_000));
    assert!(info.date.is_none_or(|date| date >= UNIX_EPOCH));
    assert_eq!(info.uuid.as_ref().unwrap().len(), 16);

    let subtitles = &file.tracks()[2];
    let number = subtitles.number;
    assert_eq!(subtitles.kind, TrackKind::Subtitle);
    assert_eq!(subtitles.language, "pt-BR");
    assert_eq!(subtitles.name.as_deref(), Some("Signs"));
    assert!(subtitles.is_forced);

    let [edition] = file.editions() else {
        panic!("wrong number of editions");
    };
    assert_eq!(edition.uid, Some(7));
    let [first, second] = &edition.chapters[..] else {
        panic!("wrong number of chapters");
    };
    assert_eq!((first.start, first.end), (0, Some(1_000_000_000)));
    assert_eq!(first.names[1].text, "En attendant");
    assert_eq!(first.chapters[0].start, 500_000_000);
    assert_eq!(second.names[0].text, "Starting");

    let tag = file.tags().iter().find(|tag| tag.level == 70).unwrap();
    assert_eq!(tag.level_name.as_deref(), Some("COLLECTION"));
    assert_eq!(tag.entries[0].name, "TITLE");
    assert_eq!(tag.entries[0].text.as_deref(), Some("Moonforge"));
    assert_eq!(tag.entries[0].entries[0].name, "SORT_WITH");

    let attachment = file.attachments()[0].clone();
    assert_eq!(attachment.name, "notes.txt");
    assert_eq!(attachment.media_type, "text/plain");
    assert_eq!(attachment.description.as_deref(), Some("Notes"));
    assert_eq!(attachment.size(), 19);
    let data = file.read_attachment(&attachment).unwrap();
    assert_eq!(data, b"Notes on Moonforge\n");

    file.select_tracks(|track| track.number == number);
    let frames = frames(&mut file);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].time(), Some(200_000_000));
    assert_eq!(frames[0].duration(), Some(700_000_000));
    assert_eq!(frames[1].data(), b"Then we start <i>without</i> it.");
}

/// Seeks to many times, for each track, and compares with all frames.
#[test]
fn seeking() {
    for name in ["clip.mkv", "live.mkv", "clip.webm", "merged.mkv"] {
        let mut file = clip(name);
        let all = frames(&mut file);
        let same = |a: &Frame, b: &Frame| {
            (a.track(), a.time(), a.data()) == (b.track(), b.time(), b.data())
        };
        let tracks: Vec<_> = file.tracks().iter().map(|t| (t.number, t.kind)).collect();
        for &(track, _) in &tracks {
            for time in (-100..2200).step_by(37).map(|time| time * 1_000_000) {
                file.seek(track, time).unwrap();
                let rest = frames(&mut file);
                let first = rest.iter().find(|f| f.track() == track).unwrap();
                let keys = all.iter().filter(|f| f.track() == track && f.is_key());
                let mut before = keys.clone().filter(|key| key.time().unwrap() <= time);
                match before.next_back() {
                    // Laced audio starts with the first frame of a block.
                    Some(best) if name == "merged.mkv" && track == 2 => {
                        let distance = best.time().unwrap() - first.time().unwrap();
                        assert!((0..8 * 24_000_000).contains(&distance));
                    }
                    Some(best) => assert!(same(first, best), "{name} {track} {time}"),
                    None => assert!(same(first, keys.clone().next().unwrap())),
                }
                // Each track goes on to the end without a gap.
                for &(track, _) in &tracks {
                    let rest = || rest.iter().filter(|f| f.track() == track);
                    let all = all.iter().filter(|f| f.track() == track);
                    let count = rest().count();
                    let skipped = all.clone().count() - count;
                    assert!(all.skip(skipped).zip(rest()).all(|(a, b)| same(a, b)));
                    assert!(rest().next().is_none_or(Frame::is_key));
                }
            }
        }
    }
}
